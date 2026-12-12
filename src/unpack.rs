use crate::AppResult;
use mdictlib::{ChecksumPolicy, Limits, MddFile, MdxFile, OpenOptions};
use std::collections::BTreeSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Component, Path, PathBuf};

pub fn inspect(input: &Path) -> AppResult<()> {
    let input = canonical_input(input)?;
    if is_mdd(&input) {
        let volumes = discover_mdd_volumes(&input)?;
        println!("类型：MDD");
        println!("分卷：{}", volumes.len());
        print_volume_gaps(&volumes);
        for volume in volumes {
            let file = MddFile::open_with_options(&volume, &open_options())?;
            print_header(file.header());
            println!("文件：{}", volume.display());
            println!("资源数：{}", file.len());
            let mut largest: Option<(u64, String)> = None;
            for span in file.spans() {
                let span = span?;
                span.copy_to(&mut io::sink())?;
                if largest
                    .as_ref()
                    .is_none_or(|(current_size, _)| span.len() > *current_size)
                {
                    largest = Some((span.len(), span.key().to_owned()));
                }
            }
            if let Some((size, key)) = largest {
                println!("最大单项资源：{key}（{size} bytes）");
            }
            println!();
        }
    } else {
        let file = MdxFile::open_with_options(&input, &open_options())?;
        println!("类型：MDX");
        print_header(file.header());
        println!("文件：{}", input.display());
        println!("词条数：{}", file.len());
        let positions = crate::order::read(&file)?;
        if positions.is_some() {
            println!("已验证原始词条顺序表");
        }
        let amb = crate::is_amb(file.header().description().unwrap_or_default());
        for (physical, entry) in file.entries().enumerate() {
            let entry = entry?;
            if amb && let Some(positions) = &positions {
                workbench_body(entry.text(), positions[physical])?;
            }
        }
        println!("解析器内存：{} bytes", file.memory_usage()?.current_bytes());
    }
    println!("已通过数据校验");
    Ok(())
}

pub fn unpack(input: &Path, output: Option<&Path>) -> AppResult<()> {
    let started = std::time::Instant::now();
    let input = canonical_input(input)?;
    let mut root = output
        .map(PathBuf::from)
        .unwrap_or_else(|| default_output_dir(&input, "unpacked"));
    if output.is_none() && root.try_exists()? {
        for n in 2.. {
            root = default_output_dir(&input, &format!("unpacked_{n}"));
            if !root.try_exists()? {
                break;
            }
        }
    }
    if root.try_exists()?
        && (!root.is_dir() || root.read_dir()?.next().is_some() || root.is_symlink())
    {
        return Err(format!("请选择新的或空的输出目录：{}", root.display()).into());
    }
    let parent = root
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let stage = tempfile::tempdir_in(parent)?;
    if is_mdd(&input) {
        unpack_mdd(&input, stage.path())?;
    } else {
        unpack_mdx(&input, stage.path())?;
    }
    if root.try_exists()? {
        fs::remove_dir(&root)?;
    }
    fs::rename(stage.path(), &root)?;
    println!("完成：{}", root.display());
    println!("解包用时：{:.2} 秒", started.elapsed().as_secs_f64());
    Ok(())
}

fn split_order_tag(text: &str) -> Option<(u64, &str)> {
    let (body, tag) = text.rsplit_once('\n')?;
    let id = tag.strip_prefix(crate::ORDER_TAG)?.strip_suffix("</div>")?;
    Some((id.parse().ok()?, body))
}

fn ordered_body(text: &str) -> (u64, &str) {
    let trimmed = text.trim_end_matches(['\0', '\r', '\n']);
    if let Some((index, body)) = split_order_tag(trimmed) {
        return (index, body.strip_suffix('\r').unwrap_or(body));
    }
    (u64::MAX, trimmed)
}

fn workbench_body(text: &str, source: usize) -> AppResult<&str> {
    if crate::pack::is_link(text) {
        return Ok(text);
    }
    let expected = source as u64 + 1;
    match split_order_tag(text) {
        Some((id, body)) if id == expected => Ok(body),
        _ => Err(format!("第 {expected} 条的 AMB 序号与顺序表不符").into()),
    }
}

fn unpack_mdx(input: &Path, root: &Path) -> AppResult<()> {
    let stem = input
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dictionary".to_owned());
    let text_path = root.join(format!("{stem}.txt"));
    let file = MdxFile::open_with_options(input, &open_options())?;
    let description = file.header().description().unwrap_or("");
    if !description.is_empty() {
        fs::write(root.join(format!("{stem}.info.html")), description)?;
    }
    let amb = crate::is_amb(description);
    let positions = crate::order::read(&file)?;
    let legacy = positions.is_none() && amb;
    let reorder = positions.as_ref().is_some_and(|rows| !rows.is_sorted());
    const BUFFER_SIZE: usize = 1024 * 1024;
    let mut spool = if legacy || reorder {
        Some(BufWriter::with_capacity(
            BUFFER_SIZE,
            tempfile::tempfile_in(root)?,
        ))
    } else {
        None
    };
    let mut text = BufWriter::with_capacity(BUFFER_SIZE, File::create_new(&text_path)?);
    let mut offsets = Vec::new();
    if reorder {
        offsets.resize(usize::try_from(file.len())?, (0u64, 0usize, 0usize));
    }
    let mut position = 0usize;
    let metadata_dir = root.join("_MdxWorkbench");
    fs::create_dir_all(&metadata_dir)?;
    fs::write(metadata_dir.join("header.xml"), file.header().raw_xml())?;
    if let Some(style) = file.header().attribute("StyleSheet") {
        fs::write(metadata_dir.join("style.css"), style)?;
    }
    let mut count = 0u64;

    for (physical, entry) in file.entries().enumerate() {
        let entry = entry?;
        let (index, body) = match &positions {
            Some(positions) => {
                let source = positions[physical];
                let body = if amb {
                    workbench_body(entry.text(), source)?
                } else {
                    entry.text()
                };
                (source as u64, body)
            }
            None if amb => ordered_body(entry.text()),
            None => (physical as u64, entry.text()),
        };
        if let Some(storage) = &mut spool {
            let start = position;
            writeln!(storage, "{}\n{body}\n</>", entry.key())?;
            position += entry.key().len() + body.len() + b"\n\n</>\n".len();
            if legacy {
                offsets.push((index, start, position));
            } else {
                offsets[index as usize] = (index, start, position);
            }
        } else {
            writeln!(text, "{}\n{body}\n</>", entry.key())?;
        }
        count += 1;
        if count.is_multiple_of(10_000) {
            println!("已解包 {count} 个词条");
        }
    }
    if count != file.len() {
        return Err("实际词条数与词典声明不符".into());
    }
    if let Some(mut storage) = spool
        && !offsets.is_empty()
    {
        storage.flush()?;
        // SAFETY: the anonymous file is private to this operation. No writes or
        // truncation occur between flushing it and dropping the read-only map.
        let records = unsafe { memmap2::Mmap::map(storage.get_ref())? };
        if records.len() != position {
            return Err("词条排序缓存不完整".into());
        }
        println!("正在按原始序号写入 {count} 个词条…");
        if legacy {
            offsets.sort_unstable();
        }
        for (_, start, end) in offsets {
            text.write_all(&records[start..end])?;
        }
    }
    text.flush()?;
    write_info(
        &metadata_dir,
        &format!(
            "MDX\n源文件：{}\n词条数：{count}\n错误数：0\n版本：{}\n编码：{}\n",
            input.display(),
            file.header().generated_by_engine_version(),
            file.header().encoding_label().unwrap_or("未声明")
        ),
    )?;
    println!("词条数：{count}");
    Ok(())
}

fn unpack_mdd(input: &Path, root: &Path) -> AppResult<()> {
    let root = fs::canonicalize(root)?;
    let volumes = discover_mdd_volumes(input)?;
    print_volume_gaps(&volumes);
    let metadata_dir = root.join("_MdxWorkbench");
    fs::create_dir_all(&metadata_dir)?;
    let mut report = BufWriter::new(File::create(metadata_dir.join("extract-report.tsv"))?);
    writeln!(report, "volume\tordinal\tkey\tbytes\toutput\tstatus")?;
    let mut total = 0u64;
    let mut used_paths = BTreeSet::new();

    for (volume_index, volume) in volumes.iter().enumerate() {
        let file = MddFile::open_with_options(volume, &open_options())?;
        println!(
            "正在解包分卷 {}：{}（{} 个资源）",
            volume_index + 1,
            volume.display(),
            file.len()
        );
        for span_result in file.spans() {
            let span = span_result?;
            let ordinal = span.ordinal().get();
            let key = span.key();
            let relative = safe_resource_path(key).map_err(|e| format!("{key}: {e}"))?;
            let mut destination = root.join(&relative);
            let normalized_key = relative.to_string_lossy().to_lowercase();
            if !used_paths.insert(normalized_key.clone()) {
                let name = destination
                    .file_name()
                    .map(|value| value.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "resource".to_owned());
                let mut duplicate_index = 0u64;
                loop {
                    let suffix = if duplicate_index == 0 {
                        format!(".__duplicate_{ordinal}")
                    } else {
                        format!(".__duplicate_{ordinal}_{duplicate_index}")
                    };
                    destination.set_file_name(format!("{name}{suffix}"));
                    let duplicate_key = destination
                        .strip_prefix(&root)?
                        .to_string_lossy()
                        .to_lowercase();
                    if used_paths.insert(duplicate_key) {
                        break;
                    }
                    duplicate_index += 1;
                }
            }
            ensure_safe_parent(&root, &relative)?;
            let mut output_file = File::create_new(&destination)?;
            let bytes = span
                .copy_to(&mut output_file)
                .map_err(|e| format!("{key}: {e}"))?;
            total += 1;
            writeln!(
                report,
                "{}\t{}\t{}\t{}\t{}\tok",
                volume.display(),
                ordinal,
                key,
                bytes,
                destination.strip_prefix(&root)?.display()
            )?;
            if total.is_multiple_of(1_000) {
                println!("已解包 {total} 个资源");
            }
        }
    }
    report.flush()?;
    write_info(
        &metadata_dir,
        &format!(
            "MDD\n源文件：{}\n分卷数：{}\n资源数：{}\n错误数：0\n",
            input.display(),
            volumes.len(),
            total
        ),
    )?;
    println!("资源数：{total}");
    Ok(())
}

pub(crate) fn open_options() -> OpenOptions {
    OpenOptions::new()
        .with_limits(Limits::large_dictionary())
        .with_checksum_policy(ChecksumPolicy::Verify)
}

fn print_header(header: &mdictlib::Header) {
    println!("标题：{}", header.title().unwrap_or("未声明"));
    println!("生成版本：{}", header.generated_by_engine_version());
    println!("所需版本：{}", header.required_engine_version());
    println!(
        "编码：{}",
        header.encoding_label().unwrap_or("MDD 固定 UTF-16LE")
    );
    println!("压缩/格式：{}", header.format().unwrap_or("未声明"));
    println!("加密标志：{}", header.encryption_bits());
}

fn is_mdd(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("mdd"))
}

fn canonical_input(path: &Path) -> AppResult<PathBuf> {
    if !path.exists() {
        return Err(format!("找不到文件：{}", path.display()).into());
    }
    Ok(fs::canonicalize(path)?)
}

fn default_output_dir(input: &Path, suffix: &str) -> PathBuf {
    let stem = input
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dictionary".to_owned());
    input.with_file_name(format!("{stem}_{suffix}"))
}

fn discover_mdd_volumes(input: &Path) -> AppResult<Vec<PathBuf>> {
    let parent = input.parent().unwrap_or_else(|| Path::new("."));
    let file_name = input
        .file_name()
        .ok_or_else(|| "MDD 路径没有文件名".to_owned())?
        .to_string_lossy();
    let (base_name, selected_volume) = if let Some((base, number)) = split_volume_name(&file_name) {
        (base.to_owned(), Some(number))
    } else {
        (file_name.to_string(), None)
    };
    let base_path = parent.join(&base_name);
    let mut volumes = Vec::new();
    if base_path.exists() {
        volumes.push(base_path);
    } else if selected_volume.is_none() {
        volumes.push(input.to_path_buf());
    }
    let mut numbered = Vec::new();
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((base, number)) = split_volume_name(&name)
            && base.eq_ignore_ascii_case(&base_name)
        {
            numbered.push((number, entry.path()));
        }
    }
    numbered.sort_by_key(|(number, _)| *number);
    for (_, path) in numbered {
        volumes.push(path);
    }
    volumes.sort_by(|left, right| {
        let left_number = split_volume_name(&left.file_name().unwrap().to_string_lossy())
            .map(|(_, number)| number)
            .unwrap_or(0);
        let right_number = split_volume_name(&right.file_name().unwrap().to_string_lossy())
            .map(|(_, number)| number)
            .unwrap_or(0);
        left_number.cmp(&right_number)
    });
    volumes.dedup();
    if volumes.is_empty() {
        return Err(format!("找不到 MDD 分卷：{}", input.display()).into());
    }
    Ok(volumes)
}

fn print_volume_gaps(volumes: &[PathBuf]) {
    if volumes
        .first()
        .and_then(|p| p.file_name())
        .is_some_and(|s| split_volume_name(&s.to_string_lossy()).is_some())
    {
        println!("注意：未找到 MDD 主卷，仅处理现有分卷");
    }
    let present = volumes
        .iter()
        .filter_map(|volume| {
            volume
                .file_name()
                .and_then(|name| split_volume_name(&name.to_string_lossy()))
                .map(|(_, number)| number)
        })
        .collect::<BTreeSet<_>>();
    let mut expected = 1u32;
    let mut gaps = Vec::new();
    for number in present.range(1..) {
        if *number > expected {
            let end = number - 1;
            if end == expected {
                gaps.push(expected.to_string());
            } else {
                gaps.push(format!("{expected}-{end}"));
            }
        }
        expected = number.saturating_add(1);
    }
    if !gaps.is_empty() {
        println!("注意：MDD 分卷编号有缺失：{}", gaps.join(", "));
    }
}

pub(crate) fn split_volume_name(name: &str) -> Option<(String, u32)> {
    let stem = name.get(..name.len().checked_sub(4)?)?;
    if !name.to_ascii_lowercase().ends_with(".mdd") {
        return None;
    }
    let (base, number) = stem.rsplit_once('.')?;
    Some((format!("{base}.mdd"), number.parse().ok()?))
}

fn safe_resource_path(key: &str) -> AppResult<PathBuf> {
    let normalized = key.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err("资源键为空".into());
    }
    let mut output = PathBuf::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            return Err("资源键包含危险路径片段".into());
        }
        if output.as_os_str().is_empty() && part.eq_ignore_ascii_case("_MdxWorkbench") {
            output.push("_MdxWorkbench.__resources__");
        } else {
            output.push(part);
        }
    }
    if output.as_os_str().is_empty()
        || output
            .components()
            .any(|component| matches!(component, Component::RootDir | Component::Prefix(_)))
    {
        return Err("资源键无法安全映射到输出目录".into());
    }
    Ok(output)
}

fn ensure_safe_parent(root: &Path, relative: &Path) -> AppResult<()> {
    let mut current = root.to_path_buf();
    for component in relative
        .components()
        .take(relative.components().count().saturating_sub(1))
    {
        let Component::Normal(part) = component else {
            return Err("资源路径包含非法目录项".into());
        };
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(format!("输出目录中存在符号链接：{}", current.display()).into());
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(format!("输出路径被普通文件占用：{}", current.display()).into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::create_dir(&current)?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

fn write_info(root: &Path, text: &str) -> AppResult<()> {
    let mut file = BufWriter::new(File::create(root.join("info.txt"))?);
    file.write_all(text.as_bytes())?;
    file.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{ordered_body, safe_resource_path};
    use std::path::PathBuf;

    #[test]
    fn legacy_amb_orders_only_tagged_bodies() {
        let entry = format!("old\r\n{}00000007</div>\r\n\0", crate::ORDER_TAG);
        assert_eq!(ordered_body(&entry), (7, "old"));
        assert_eq!(ordered_body("@@@LINK=old\r\n"), (u64::MAX, "@@@LINK=old"));
    }

    #[test]
    fn resource_keys_are_normalized_without_leaving_the_output_tree() {
        assert_eq!(
            safe_resource_path("\\images\\photo.png").unwrap(),
            PathBuf::from("images/photo.png")
        );
        assert!(safe_resource_path("/../../outside.txt").is_err());
        assert!(safe_resource_path("/C:/outside.txt").is_err());
    }
}
