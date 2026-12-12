use crate::AppResult;
use crate::format::{
    Adler32, COPY_BUFFER, KEY_BLOCK_TARGET, RECORD_BLOCK_TARGET, adler32, envelope, escape_xml,
    mdd_header, put_u16_be, put_u64_be, utf16le,
};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};
use tempfile::NamedTempFile;

struct Resource {
    key: String,
    path: PathBuf,
    size: u64,
    offset: u64,
    modified: Option<SystemTime>,
}

struct MdxEntrySource {
    key: String,
    source_index: usize,
    body_start: u64,
    body_len: u64,
    record_offset: u64,
}

fn body_end(entries: &[MdxEntrySource]) -> u64 {
    entries
        .last()
        .map_or(0, |entry| entry.body_start + entry.body_len)
}

struct KeyBlockMeta {
    count: u64,
    first: String,
    last: String,
    compressed_size: u64,
    decompressed_size: u64,
}

struct RecordBlockMeta {
    compressed_size: u64,
    decompressed_size: u64,
}

struct RecordGroup {
    start: usize,
    end: usize,
    decompressed_size: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordCompression {
    Stored,
    Zlib,
}

const MAX_RECORD_BLOCK_BYTES: u64 = 512 * 1024 * 1024;
const BLOCKS_PER_BATCH: usize = 128;
pub const DEFAULT_VOLUME_BYTES: u64 = 1536 * 1024 * 1024;
type PendingFiles = Vec<(NamedTempFile, PathBuf)>;

pub fn bundle(source: &Path, output: &Path, simp_trad: bool) -> AppResult<()> {
    if !source.is_file() {
        return Err("请提供 TXT 文件，纯文本目录请用 pack-mdx".into());
    }
    let info = source.with_file_name("info.html");
    let mut description = if info.try_exists()? {
        fs::read_to_string(info)?.trim_end().to_owned()
    } else {
        String::new()
    };
    let title = source.file_stem().unwrap().to_string_lossy();
    description.push_str(&format!(
        "\n<div><br/>{title}, packed with AutoMdxBuilder 1.6 (MdxWorkbench).<br/></div>\n"
    ));
    let mdd = output.with_extension("mdd");
    let data = source.with_file_name("data");
    let mdx = stage_mdx(source, output, &description, simp_trad)?;
    let mut pending = vec![(mdx, output.to_owned())];
    if data.is_dir() {
        pending.extend(stage_mdd(&data, &mdd, false, DEFAULT_VOLUME_BYTES)?);
    } else {
        check_mdd_output(&mdd)?;
    }
    publish_set(pending)?;
    println!("词典打包完成：{}", output.display());
    Ok(())
}

pub fn pack_mdx_with_options(
    source: &Path,
    output: &Path,
    description: &str,
    simp_trad: bool,
) -> AppResult<()> {
    let temporary = stage_mdx(source, output, description, simp_trad)?;
    publish(temporary, output)?;
    println!("打包完成：{}", output.display());
    Ok(())
}

fn stage_mdx(
    source: &Path,
    output: &Path,
    description: &str,
    simp_trad: bool,
) -> AppResult<NamedTempFile> {
    let started = Instant::now();
    check_output(output, "mdx")?;
    if !source.exists() {
        return Err(format!("找不到 MDX 源：{}", source.display()).into());
    }
    fs::create_dir_all(output_parent(output))?;
    let inputs = collect_text_inputs(source)?;
    if inputs.is_empty() {
        return Err("源路径中没有找到 .txt 词条文件".into());
    }
    let title = if source.is_dir() {
        source.file_name().unwrap_or_default().to_string_lossy()
    } else {
        source.file_stem().unwrap_or_default().to_string_lossy()
    };
    let scratch = tempfile::tempdir_in(output_parent(output))?;
    let mut record_source =
        BufWriter::with_capacity(COPY_BUFFER, tempfile::tempfile_in(scratch.path())?);
    let mut entries = Vec::new();

    for path in &inputs {
        println!("读取：{}", path.display());
        parse_text_source(
            path,
            &mut record_source,
            &mut entries,
            crate::is_amb(description),
        )?;
    }
    if entries.is_empty() {
        return Err("文本源中没有词条".into());
    }
    if simp_trad {
        let mut links = Vec::new();
        let mut body_start = body_end(&entries);
        for (key, original) in crate::chinese::aliases(entries.iter().map(|e| e.key.as_str())) {
            validate_mdx_key(source, 0, &key)?;
            write!(record_source, "@@@LINK={original}")?;
            let body_len = (8 + original.len()) as u64;
            links.push(MdxEntrySource {
                key,
                source_index: entries.len() + links.len(),
                body_start,
                body_len,
                record_offset: 0,
            });
            body_start += body_len;
        }
        println!("新增繁简跳转：{}", links.len());
        entries.append(&mut links);
    }
    record_source.flush()?;
    let source_len = body_end(&entries);
    if record_source.get_ref().metadata()?.len() != source_len {
        return Err("词条正文缓存不完整".into());
    }
    println!("正在排序并建立索引：{} 个词条", entries.len());
    // Cache the old character-wise collation once per key. Equal keys stay in source order.
    entries.par_sort_by_cached_key(|entry| {
        entry
            .key
            .chars()
            .flat_map(char::to_lowercase)
            .collect::<String>()
    });
    let mut record_offset = 0u64;
    for entry in &mut entries {
        entry.record_offset = record_offset;
        record_offset = record_offset
            .checked_add(entry.body_len)
            .ok_or("MDX 正文总大小超出格式范围")?;
    }

    let mut key_spool = NamedTempFile::new_in(scratch.path())?;
    let key_blocks = build_mdx_key_blocks(&entries, &mut key_spool)?;
    key_spool.as_file_mut().flush()?;
    let key_index = build_key_index(&key_blocks, false)?;
    let key_index_block = envelope(&key_index);
    let key_blocks_len = key_blocks
        .iter()
        .try_fold(0u64, |total, block| {
            total.checked_add(block.compressed_size)
        })
        .ok_or("MDX key block section is too large")?;

    let mut temporary = temporary_output(output)?;
    write_header(temporary.as_file_mut(), &title, Some(description))?;
    write_keyword_section(
        temporary.as_file_mut(),
        entries.len() as u64,
        &key_blocks,
        key_index.len() as u64,
        &key_index_block,
        key_blocks_len,
        key_spool.as_file_mut(),
    )?;
    let records = if source_len == 0 {
        None
    } else {
        // SAFETY: this anonymous scratch file is private, flushed and never
        // modified or truncated while the read-only mapping is in use.
        Some(unsafe { memmap2::Mmap::map(record_source.get_ref())? })
    };
    let record_blocks = write_mdx_record_section(
        temporary.as_file_mut(),
        &entries,
        records.as_deref().unwrap_or_default(),
    )?;
    crate::order::write(
        temporary.as_file_mut(),
        entries.iter().map(|e| e.source_index),
    )?;
    temporary.as_file_mut().sync_all()?;
    let total_size = temporary.as_file().metadata()?.len();
    println!("词条：{}，文件大小：{} bytes", entries.len(), total_size);
    println!("正文分块：{}", record_blocks.len());
    println!("MDX 打包用时：{:.2} 秒", started.elapsed().as_secs_f64());
    Ok(temporary)
}

fn parse_text_source(
    path: &Path,
    record_source: &mut impl Write,
    entries: &mut Vec<MdxEntrySource>,
    amb: bool,
) -> AppResult<()> {
    let mut reader = BufReader::with_capacity(COPY_BUFFER, File::open(path)?);
    let mut first = String::new();
    if reader.read_line(&mut first)? == 0 {
        return Ok(());
    }
    let first_content = strip_line_ending(&first);
    let first_content = first_content
        .strip_prefix('\u{feff}')
        .unwrap_or(first_content);
    if first_content.contains('\t') {
        add_tab_entry(path, 1, first_content, record_source, entries, amb)?;
        let mut line = String::new();
        let mut line_number = 1u64;
        loop {
            line.clear();
            if reader.read_line(&mut line)? == 0 {
                break;
            }
            line_number += 1;
            add_tab_entry(
                path,
                line_number,
                strip_line_ending(&line),
                record_source,
                entries,
                amb,
            )?;
        }
        return Ok(());
    }

    if first_content.is_empty() {
        return Err(format!("{} 第 1 行：词目不能为空", path.display()).into());
    }
    validate_mdx_key(path, 1, first_content)?;
    let mut line = String::new();
    let mut key = Some(first_content.to_owned());
    let mut body_len = 0u64;
    let mut line_number = 1u64;
    let mut link = false;
    let mut has_body = false;

    loop {
        line.clear();
        let bytes = reader.read_line(&mut line)?;
        if bytes == 0 {
            break;
        }
        line_number += 1;
        let content = strip_line_ending(&line);

        if key.is_none() {
            if content.is_empty() {
                return Err(format!("{} 第 {line_number} 行：词目不能为空", path.display()).into());
            }
            validate_mdx_key(path, line_number, content)?;
            key = Some(content.to_owned());
            body_len = 0;
            has_body = false;
            link = false;
            continue;
        }

        if content == "</>" {
            let entry_key = key.take().unwrap();
            if amb && !link {
                body_len += write_order_tag(record_source, entries.len())?;
            }
            validate_mdx_body(path, line_number, body_len)?;
            entries.push(MdxEntrySource {
                key: entry_key,
                source_index: entries.len(),
                body_start: body_end(entries),
                body_len,
                record_offset: 0,
            });
            continue;
        }

        if has_body {
            record_source.write_all(b"\n")?;
            body_len += 1;
        } else {
            link = is_link(content);
            has_body = true;
        }
        record_source.write_all(content.as_bytes())?;
        body_len = body_len
            .checked_add(content.len() as u64)
            .ok_or("MDX 词条正文过长")?;
    }

    if key.is_some() {
        return Err(format!("{} 末尾词条缺少独立一行 `</>` 结束标记", path.display()).into());
    }
    Ok(())
}

pub(crate) fn is_link(text: &str) -> bool {
    text.get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case("@@@LINK="))
}

fn write_order_tag(file: &mut impl Write, index: usize) -> AppResult<u64> {
    let tag = format!("\n{}{:08}</div>", crate::ORDER_TAG, index + 1);
    file.write_all(tag.as_bytes())?;
    Ok(tag.len() as u64)
}

fn add_tab_entry(
    path: &Path,
    line_number: u64,
    line: &str,
    record_source: &mut impl Write,
    entries: &mut Vec<MdxEntrySource>,
    amb: bool,
) -> AppResult<()> {
    let (key, body) = line.split_once('\t').ok_or_else(|| {
        format!(
            "{} 第 {line_number} 行：检测为“词目<TAB>正文”格式，但这一行没有 TAB",
            path.display()
        )
    })?;
    if key.is_empty() {
        return Err(format!("{} 第 {line_number} 行：词目不能为空", path.display()).into());
    }
    validate_mdx_key(path, line_number, key)?;
    record_source.write_all(body.as_bytes())?;
    let mut body_len = u64::try_from(body.len())?;
    if amb && !is_link(body) {
        body_len += write_order_tag(record_source, entries.len())?;
    }
    validate_mdx_body(path, line_number, body_len)?;
    entries.push(MdxEntrySource {
        key: key.to_owned(),
        source_index: entries.len(),
        body_start: body_end(entries),
        body_len,
        record_offset: 0,
    });
    Ok(())
}

fn validate_mdx_key(path: &Path, line_number: u64, key: &str) -> AppResult<()> {
    if key.contains('\0') {
        return Err(format!(
            "{} 第 {line_number} 行：词目含有不可用的 NUL 字符",
            path.display()
        )
        .into());
    }
    if key.len() > u16::MAX as usize {
        return Err(format!(
            "{} 第 {line_number} 行：词目超过 MDX v2 长度上限",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn validate_mdx_body(path: &Path, line_number: u64, body_len: u64) -> AppResult<()> {
    const MAX_BODY_BYTES: u64 = 512 * 1024 * 1024;
    if body_len > MAX_BODY_BYTES {
        return Err(format!(
            "{} 第 {line_number} 行：正文超过 512 MiB 的单词条上限",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn strip_line_ending(line: &str) -> &str {
    let line = line.strip_suffix('\n').unwrap_or(line);
    line.strip_suffix('\r').unwrap_or(line)
}

fn collect_text_inputs(source: &Path) -> AppResult<Vec<PathBuf>> {
    if source.is_file() {
        if source
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
        {
            return Ok(vec![source.to_path_buf()]);
        }
        return Err("MDX 源文件必须是 UTF-8 编码的 .txt 文件".into());
    }
    let mut paths = Vec::new();
    collect_text_recursive(source, &mut paths)?;
    paths.sort();
    Ok(paths)
}

fn collect_text_recursive(directory: &Path, paths: &mut Vec<PathBuf>) -> AppResult<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("_MdxWorkbench")
            {
                continue;
            }
            collect_text_recursive(&path, paths)?;
        } else if file_type.is_file()
            && path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"))
        {
            paths.push(path);
        }
    }
    Ok(())
}

pub fn pack_mdd(source: &Path, output: &Path, compact: bool, volume_bytes: u64) -> AppResult<()> {
    let pending = stage_mdd(source, output, compact, volume_bytes)?;
    let count = pending.len();
    publish_set(pending)?;
    println!("打包完成：{}（共 {count} 卷）", output.display());
    Ok(())
}

fn check_mdd_output(output: &Path) -> AppResult<()> {
    check_output(output, "mdd")?;
    fs::create_dir_all(output_parent(output))?;
    let name = output.file_name().unwrap().to_string_lossy();
    for entry in fs::read_dir(output_parent(output))? {
        let entry = entry?;
        if let Some((base, _)) =
            crate::unpack::split_volume_name(&entry.file_name().to_string_lossy())
            && base.eq_ignore_ascii_case(&name)
        {
            return Err(format!("已有同名分卷，请换一个输出名：{}", entry.path().display()).into());
        }
    }
    Ok(())
}

fn stage_mdd(
    source: &Path,
    output: &Path,
    compact: bool,
    volume_bytes: u64,
) -> AppResult<PendingFiles> {
    check_mdd_output(output)?;
    let compression = if compact {
        RecordCompression::Zlib
    } else {
        RecordCompression::Stored
    };
    if !source.is_dir() {
        return Err(format!("MDD 源必须是资源目录：{}", source.display()).into());
    }
    let source_root = fs::canonicalize(source)?;
    let output_path = absolute_output_path(output)?;
    if output_path.starts_with(&source_root) {
        return Err("MDD 输出文件必须放在资源目录之外".into());
    }
    let mut resources = Vec::new();
    collect_resources(&source_root, &source_root, &mut resources)?;
    if resources.is_empty() {
        return Err("资源目录为空".into());
    }
    resources.sort_by(|left, right| {
        mdd_collation(&left.key, &right.key).then_with(|| left.key.cmp(&right.key))
    });
    let title = source_root
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let mut pending = Vec::new();
    let mut remaining = resources.as_mut_slice();
    while !remaining.is_empty() {
        let mut bytes = 0u64;
        let mut count = 0;
        for resource in remaining.iter_mut() {
            let next = bytes
                .checked_add(resource.size)
                .ok_or("资源总大小超出 MDD 格式范围")?;
            if count > 0 && next > volume_bytes {
                break;
            }
            resource.offset = bytes;
            bytes = next;
            count += 1;
        }
        let (volume, rest) = remaining.split_at_mut(count);
        let path = if pending.is_empty() {
            output.to_owned()
        } else {
            output.with_extension(format!("{}.mdd", pending.len()))
        };
        let temp = write_volume(volume, &path, &title, compression)?;
        pending.push((temp, path));
        remaining = rest;
    }
    Ok(pending)
}

fn publish_set(pending: PendingFiles) -> AppResult<()> {
    // Publish numbered volumes first, then the primary MDD, then the MDX.
    let mut published = Vec::new();
    for (temp, path) in pending.into_iter().rev() {
        if let Err(error) = publish(temp, &path) {
            for previous in published {
                fs::remove_file(previous)?;
            }
            return Err(error);
        }
        published.push(path);
    }
    Ok(())
}

fn write_volume(
    resources: &[Resource],
    output: &Path,
    title: &str,
    compression: RecordCompression,
) -> AppResult<NamedTempFile> {
    println!("资源文件：{}", resources.len());
    let scratch = tempfile::tempdir_in(output_parent(output))?;
    let mut key_spool = NamedTempFile::new_in(scratch.path())?;

    let key_blocks = build_key_blocks(resources, &mut key_spool)?;
    key_spool.as_file_mut().flush()?;

    let key_index = build_key_index(&key_blocks, true)?;
    let key_index_block = envelope(&key_index);
    let key_blocks_len = key_blocks
        .iter()
        .try_fold(0u64, |total, block| {
            total.checked_add(block.compressed_size)
        })
        .ok_or("MDD key block section is too large")?;

    let mut temporary = temporary_output(output)?;
    write_header(temporary.as_file_mut(), title, None)?;
    write_keyword_section(
        temporary.as_file_mut(),
        resources.len() as u64,
        &key_blocks,
        key_index.len() as u64,
        &key_index_block,
        key_blocks_len,
        key_spool.as_file_mut(),
    )?;
    let record_blocks = write_record_section(temporary.as_file_mut(), resources, compression)?;
    temporary.as_file_mut().flush()?;
    temporary.as_file_mut().sync_all()?;
    let total_size = temporary.as_file().metadata()?.len();
    println!(
        "资源：{}，分块：{}，压缩：{}，文件大小：{} bytes",
        resources.len(),
        record_blocks.len(),
        match compression {
            RecordCompression::Stored => "速度优先",
            RecordCompression::Zlib => "体积优先",
        },
        total_size
    );
    Ok(temporary)
}

fn collect_resources(
    root: &Path,
    directory: &Path,
    resources: &mut Vec<Resource>,
) -> AppResult<()> {
    let mut entries = fs::read_dir(directory)?.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let file_type = entry.file_type()?;
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_dir() {
            if entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("_MdxWorkbench")
            {
                continue;
            }
            collect_resources(root, &path, resources)?;
        } else if file_type.is_file() {
            let relative = path.strip_prefix(root)?;
            let mut key = String::from("\\");
            key.push_str(&relative.to_string_lossy().replace('/', "\\"));
            if key.encode_utf16().count() > u16::MAX as usize {
                return Err(format!("资源路径过长：{key}").into());
            }
            let metadata = entry.metadata()?;
            resources.push(Resource {
                key,
                path,
                size: metadata.len(),
                offset: 0,
                modified: metadata.modified().ok(),
            });
        }
    }
    Ok(())
}

fn mdd_collation(left: &str, right: &str) -> Ordering {
    left.chars()
        .flat_map(char::to_lowercase)
        .cmp(right.chars().flat_map(char::to_lowercase))
}

fn build_key_blocks(
    resources: &[Resource],
    spool: &mut NamedTempFile,
) -> AppResult<Vec<KeyBlockMeta>> {
    let mut metadata = Vec::new();
    let mut payload = Vec::new();
    let mut first = String::new();
    let mut last = String::new();
    let mut count = 0u64;
    for resource in resources {
        let key_bytes = utf16le(&resource.key);
        let row_bytes = 8 + key_bytes.len() + 2;
        if !payload.is_empty() && payload.len() + row_bytes > KEY_BLOCK_TARGET {
            finish_key_block(
                &mut payload,
                &mut first,
                &mut last,
                &mut count,
                spool,
                &mut metadata,
            )?;
        }
        if payload.is_empty() {
            first.clone_from(&resource.key);
        }
        put_u64_be(&mut payload, resource.offset);
        payload.extend_from_slice(&key_bytes);
        payload.extend_from_slice(&[0, 0]);
        last.clone_from(&resource.key);
        count += 1;
    }
    if !payload.is_empty() {
        finish_key_block(
            &mut payload,
            &mut first,
            &mut last,
            &mut count,
            spool,
            &mut metadata,
        )?;
    }
    Ok(metadata)
}

fn build_mdx_key_blocks(
    entries: &[MdxEntrySource],
    spool: &mut NamedTempFile,
) -> AppResult<Vec<KeyBlockMeta>> {
    let groups = plan_groups(
        entries.iter().map(|e| (8 + e.key.len() + 1) as u64),
        KEY_BLOCK_TARGET as u64,
    )?;
    let mut metadata = Vec::with_capacity(groups.len());
    let mut writer = BufWriter::with_capacity(COPY_BUFFER, spool);
    for batch in groups.chunks(BLOCKS_PER_BATCH) {
        let blocks: Vec<_> = batch
            .par_iter()
            .map(|group| {
                let mut payload = Vec::with_capacity(group.decompressed_size as usize);
                for entry in &entries[group.start..group.end] {
                    put_u64_be(&mut payload, entry.record_offset);
                    payload.extend_from_slice(entry.key.as_bytes());
                    payload.push(0);
                }
                envelope(&payload)
            })
            .collect();
        for (group, block) in batch.iter().zip(blocks) {
            writer.write_all(&block)?;
            metadata.push(KeyBlockMeta {
                count: (group.end - group.start) as u64,
                first: entries[group.start].key.clone(),
                last: entries[group.end - 1].key.clone(),
                compressed_size: block.len() as u64,
                decompressed_size: group.decompressed_size,
            });
        }
    }
    writer.flush()?;
    Ok(metadata)
}

fn finish_key_block(
    payload: &mut Vec<u8>,
    first: &mut String,
    last: &mut String,
    count: &mut u64,
    spool: &mut NamedTempFile,
    metadata: &mut Vec<KeyBlockMeta>,
) -> AppResult<()> {
    let compressed = envelope(payload);
    spool.write_all(&compressed)?;
    metadata.push(KeyBlockMeta {
        count: *count,
        first: std::mem::take(first),
        last: std::mem::take(last),
        compressed_size: compressed.len() as u64,
        decompressed_size: payload.len() as u64,
    });
    payload.clear();
    *count = 0;
    Ok(())
}

fn write_record_section(
    output: &mut File,
    resources: &[Resource],
    compression: RecordCompression,
) -> AppResult<Vec<RecordBlockMeta>> {
    let section_start = output.stream_position()?;
    let groups = plan_record_groups(resources.iter().map(|resource| resource.size))?;
    let total_bytes = groups
        .iter()
        .try_fold(0u64, |total, group| {
            total.checked_add(group.decompressed_size)
        })
        .ok_or("MDD record stream is too large")?;
    let index_len = (groups.len() as u64)
        .checked_mul(16)
        .ok_or("MDD record index is too large")?;
    write_record_placeholders(output, index_len)?;

    let mut blocks = Vec::new();
    let mut buffer = vec![0u8; COPY_BUFFER];
    let mut completed = 0u64;
    let mut next_report = 512 * 1024 * 1024u64;

    for group in &groups {
        let block = write_streamed_record_block(
            output,
            group.decompressed_size,
            compression,
            |encoder, adler| {
                let mut block_bytes = 0u64;
                for resource in &resources[group.start..group.end] {
                    let mut file = File::open(&resource.path)?;
                    verify_resource_snapshot(resource, &file)?;
                    let mut remaining = resource.size;
                    while remaining > 0 {
                        let read_len = usize::try_from(remaining.min(buffer.len() as u64))?;
                        file.read_exact(&mut buffer[..read_len])?;
                        encoder.write_all(&buffer[..read_len])?;
                        adler.update(&buffer[..read_len]);
                        remaining -= read_len as u64;
                        block_bytes += read_len as u64;
                        completed += read_len as u64;
                        if completed >= next_report {
                            println!(
                                "已读取 {:.2} GiB 资源数据",
                                completed as f64 / 1_073_741_824.0
                            );
                            next_report = next_report.saturating_add(512 * 1024 * 1024);
                        }
                    }
                    verify_resource_snapshot(resource, &file)?;
                }
                Ok(block_bytes)
            },
        )?;
        blocks.push(block);
    }
    if completed != total_bytes || blocks.len() != groups.len() {
        return Err(format!(
            "MDD 记录流不一致：读取 {completed}/{total_bytes} bytes，分块 {}/{}",
            blocks.len(),
            groups.len()
        )
        .into());
    }
    rewrite_record_index(
        output,
        section_start,
        resources.len() as u64,
        index_len,
        &blocks,
    )?;
    Ok(blocks)
}

fn write_mdx_record_section(
    output: &mut File,
    entries: &[MdxEntrySource],
    record_source: &[u8],
) -> AppResult<Vec<RecordBlockMeta>> {
    let section_start = output.stream_position()?;
    let groups = plan_record_groups(entries.iter().map(|entry| entry.body_len))?;
    let total_bytes = record_source.len() as u64;
    let index_len = (groups.len() as u64)
        .checked_mul(16)
        .ok_or("MDX record index is too large")?;
    write_record_placeholders(output, index_len)?;

    let mut blocks = Vec::with_capacity(groups.len());
    let mut writer = BufWriter::with_capacity(COPY_BUFFER, &mut *output);
    let mut completed = 0u64;
    let mut next_report = 512 * 1024 * 1024u64;
    let body = |entry: &MdxEntrySource| {
        let start = entry.body_start as usize;
        &record_source[start..start + entry.body_len as usize]
    };
    // Bound both the number of tasks and the amount of compressed data awaiting
    // ordered output. An oversized entry stays intact and streams to disk.
    let mut remaining = groups.as_slice();
    while let Some(first) = remaining.first() {
        let mut budget = (BLOCKS_PER_BATCH * RECORD_BLOCK_TARGET) as u64;
        let count = remaining
            .iter()
            .take(BLOCKS_PER_BATCH)
            .take_while(|group| {
                if group.decompressed_size > budget.min(COPY_BUFFER as u64) {
                    return false;
                }
                budget -= group.decompressed_size;
                true
            })
            .count();
        if count == 0 {
            writer.flush()?;
            let block = write_streamed_record_block(
                writer.get_mut(),
                first.decompressed_size,
                RecordCompression::Zlib,
                |encoder, adler| {
                    let mut written = 0;
                    for entry in &entries[first.start..first.end] {
                        let bytes = body(entry);
                        encoder.write_all(bytes)?;
                        adler.update(bytes);
                        written += bytes.len() as u64;
                    }
                    Ok(written)
                },
            )?;
            completed += block.decompressed_size;
            blocks.push(block);
            remaining = &remaining[1..];
        } else {
            let batch = &remaining[..count];
            let compressed = batch
                .par_iter()
                .map(|group| {
                    let mut data = Vec::with_capacity(group.decompressed_size as usize);
                    for entry in &entries[group.start..group.end] {
                        data.extend_from_slice(body(entry));
                    }
                    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(6));
                    encoder.write_all(&data)?;
                    Ok((data.len() as u64, adler32(&data), encoder.finish()?))
                })
                .collect::<AppResult<Vec<_>>>()?;
            for (group, (size, checksum, block)) in batch.iter().zip(compressed) {
                if size != group.decompressed_size {
                    return Err("MDX 正文分块大小不一致".into());
                }
                writer.write_all(&2u32.to_le_bytes())?;
                writer.write_all(&checksum.to_be_bytes())?;
                writer.write_all(&block)?;
                completed += size;
                blocks.push(RecordBlockMeta {
                    compressed_size: block.len() as u64 + 8,
                    decompressed_size: size,
                });
            }
            remaining = &remaining[count..];
        }
        if completed >= next_report {
            println!(
                "已写入 {:.2} GiB 词条正文",
                completed as f64 / 1_073_741_824.0
            );
            next_report = next_report.saturating_add(512 * 1024 * 1024);
        }
    }
    writer.flush()?;
    drop(writer);
    if completed != total_bytes || blocks.len() != groups.len() {
        return Err(format!(
            "MDX 记录流不一致：读取 {completed}/{total_bytes} bytes，分块 {}/{}",
            blocks.len(),
            groups.len()
        )
        .into());
    }
    rewrite_record_index(
        output,
        section_start,
        entries.len() as u64,
        index_len,
        &blocks,
    )?;
    Ok(blocks)
}

fn plan_record_groups(sizes: impl IntoIterator<Item = u64>) -> AppResult<Vec<RecordGroup>> {
    plan_groups(sizes, RECORD_BLOCK_TARGET as u64)
}

fn plan_groups(sizes: impl IntoIterator<Item = u64>, target: u64) -> AppResult<Vec<RecordGroup>> {
    let mut groups = Vec::new();
    let mut start = 0usize;
    let mut count = 0usize;
    let mut decompressed_size = 0u64;
    for (index, size) in sizes.into_iter().enumerate() {
        if size > MAX_RECORD_BLOCK_BYTES {
            return Err(
                format!("单条记录为 {size} bytes，超过 GoldenDict 兼容块上限 512 MiB").into(),
            );
        }
        if count > 0
            && size > 0
            && decompressed_size > 0
            && decompressed_size.saturating_add(size) > target
        {
            groups.push(RecordGroup {
                start,
                end: index,
                decompressed_size,
            });
            start = index;
            count = 0;
            decompressed_size = 0;
        }
        count += 1;
        decompressed_size = decompressed_size
            .checked_add(size)
            .ok_or("record block size overflow")?;
    }
    if count > 0 {
        groups.push(RecordGroup {
            start,
            end: start + count,
            decompressed_size,
        });
    }
    Ok(groups)
}

fn write_record_placeholders(output: &mut File, index_len: u64) -> AppResult<()> {
    output.write_all(&[0u8; 32])?;
    let mut remaining = index_len;
    let zeroes = [0u8; 4096];
    while remaining > 0 {
        let write_len = usize::try_from(remaining.min(zeroes.len() as u64))?;
        output.write_all(&zeroes[..write_len])?;
        remaining -= write_len as u64;
    }
    Ok(())
}

fn verify_resource_snapshot(resource: &Resource, file: &File) -> AppResult<()> {
    let metadata = file.metadata()?;
    if metadata.len() != resource.size
        || resource
            .modified
            .is_some_and(|modified| metadata.modified().ok() != Some(modified))
    {
        return Err(format!("打包期间源文件发生变化：{}", resource.path.display()).into());
    }
    Ok(())
}

fn write_streamed_record_block(
    output: &mut File,
    expected_size: u64,
    compression: RecordCompression,
    write_data: impl FnOnce(&mut dyn Write, &mut Adler32) -> AppResult<u64>,
) -> AppResult<RecordBlockMeta> {
    let block_start = output.stream_position()?;
    output.write_all(&[0u8; 8])?;
    let (actual_size, checksum) = {
        let mut checksum = Adler32::new();
        let actual_size = match compression {
            RecordCompression::Stored => write_data(output, &mut checksum)?,
            RecordCompression::Zlib => {
                let mut encoder = ZlibEncoder::new(&mut *output, Compression::new(6));
                let actual_size = write_data(&mut encoder, &mut checksum)?;
                encoder.finish()?;
                actual_size
            }
        };
        (actual_size, checksum.finish())
    };
    if actual_size != expected_size {
        return Err(format!(
            "record block size mismatch: wrote {actual_size}, expected {expected_size}"
        )
        .into());
    }
    let block_end = output.stream_position()?;
    output.seek(SeekFrom::Start(block_start))?;
    let compression_tag = match compression {
        RecordCompression::Stored => 0u32,
        RecordCompression::Zlib => 2u32,
    };
    output.write_all(&compression_tag.to_le_bytes())?;
    output.write_all(&checksum.to_be_bytes())?;
    output.seek(SeekFrom::Start(block_end))?;
    Ok(RecordBlockMeta {
        compressed_size: block_end - block_start,
        decompressed_size: actual_size,
    })
}

fn rewrite_record_index(
    output: &mut File,
    section_start: u64,
    entry_count: u64,
    index_len: u64,
    blocks: &[RecordBlockMeta],
) -> AppResult<()> {
    let blocks_len = blocks
        .iter()
        .try_fold(0u64, |total, block| {
            total.checked_add(block.compressed_size)
        })
        .ok_or("record block section is too large")?;
    let end = output.stream_position()?;
    output.seek(SeekFrom::Start(section_start))?;
    let mut index = Vec::with_capacity(32 + index_len as usize);
    put_u64_be(&mut index, blocks.len() as u64);
    put_u64_be(&mut index, entry_count);
    put_u64_be(&mut index, index_len);
    put_u64_be(&mut index, blocks_len);
    for block in blocks {
        put_u64_be(&mut index, block.compressed_size);
        put_u64_be(&mut index, block.decompressed_size);
    }
    output.write_all(&index)?;
    output.seek(SeekFrom::Start(end))?;
    Ok(())
}

fn build_key_index(blocks: &[KeyBlockMeta], utf16: bool) -> AppResult<Vec<u8>> {
    let mut index = Vec::new();
    for block in blocks {
        put_u64_be(&mut index, block.count);
        put_summary(&mut index, &block.first, utf16)?;
        put_summary(&mut index, &block.last, utf16)?;
        put_u64_be(&mut index, block.compressed_size);
        put_u64_be(&mut index, block.decompressed_size);
    }
    Ok(index)
}

fn put_summary(output: &mut Vec<u8>, value: &str, utf16: bool) -> AppResult<()> {
    let encoded = if utf16 {
        utf16le(value)
    } else {
        value.as_bytes().to_vec()
    };
    let units = u16::try_from(if utf16 {
        encoded.len() / 2
    } else {
        encoded.len()
    })?;
    put_u16_be(output, units);
    output.extend_from_slice(&encoded);
    output.extend_from_slice(if utf16 { &[0, 0] } else { &[0] });
    Ok(())
}

fn write_header(output: &mut File, title: &str, description: Option<&str>) -> AppResult<()> {
    let header = if let Some(description) = description {
        utf16le(&format!(
            "<Dictionary GeneratedByEngineVersion=\"2.0\" RequiredEngineVersion=\"2.0\" Encoding=\"UTF-8\" Format=\"Html\" KeyCaseSensitive=\"No\" StripKey=\"No\" {}=\"1\" Title=\"{}\" Description=\"{}\"/>\0",
            crate::order::ATTRIBUTE,
            escape_xml(title),
            escape_xml(description)
        ))
    } else {
        mdd_header(title)
    };
    output.write_all(&u32::try_from(header.len())?.to_be_bytes())?;
    output.write_all(&header)?;
    output.write_all(&adler32(&header).to_le_bytes())?;
    Ok(())
}

fn write_keyword_section(
    output: &mut File,
    entries: u64,
    blocks: &[KeyBlockMeta],
    index_size: u64,
    index_block: &[u8],
    blocks_compressed_size: u64,
    key_spool: &mut File,
) -> AppResult<()> {
    let mut keyword_header = [0u8; 40];
    keyword_header[0..8].copy_from_slice(&(blocks.len() as u64).to_be_bytes());
    keyword_header[8..16].copy_from_slice(&entries.to_be_bytes());
    keyword_header[16..24].copy_from_slice(&index_size.to_be_bytes());
    keyword_header[24..32].copy_from_slice(&(index_block.len() as u64).to_be_bytes());
    keyword_header[32..40].copy_from_slice(&blocks_compressed_size.to_be_bytes());
    let checksum = adler32(&keyword_header);
    output.write_all(&keyword_header)?;
    output.write_all(&checksum.to_be_bytes())?;
    output.write_all(index_block)?;
    key_spool.seek(SeekFrom::Start(0))?;
    io::copy(key_spool, output)?;
    Ok(())
}

fn temporary_output(output: &Path) -> AppResult<NamedTempFile> {
    let parent = output_parent(output);
    fs::create_dir_all(parent)?;
    Ok(NamedTempFile::new_in(parent)?)
}

fn check_output(output: &Path, extension: &str) -> AppResult<()> {
    if !output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(format!("输出文件扩展名必须是 .{extension}").into());
    }
    if output.try_exists()? {
        return Err(format!("目标已存在，请换一个输出名：{}", output.display()).into());
    }
    Ok(())
}

fn publish(temporary: NamedTempFile, output: &Path) -> AppResult<()> {
    temporary.persist_noclobber(output)?;
    Ok(())
}

fn output_parent(output: &Path) -> &Path {
    output
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn absolute_output_path(output: &Path) -> AppResult<PathBuf> {
    let parent = fs::canonicalize(output_parent(output))?;
    let name = output
        .file_name()
        .ok_or_else(|| "输出路径必须包含文件名".to_owned())?;
    Ok(parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdictlib::{ChecksumPolicy, MddFile, MdxFile, OpenOptions};

    fn exported_text(mdx: &Path) -> String {
        let dest = mdx.with_extension("unpacked");
        crate::unpack::unpack(mdx, Some(&dest)).unwrap();
        fs::read_to_string(dest.join(mdx.file_stem().unwrap()).with_extension("txt")).unwrap()
    }

    #[test]
    fn preserves_source_order_without_changing_lookup_or_link_targets() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.txt");
        let original = format!(
            "zeta\nline one\nline two\n\n</>\nbeta\n@@@LINK=zeta\n</>\nalpha\nfirst\n</>\n\
             ALPHA\nsecond\n</>\ngamma\n@@@link=alpha\n</>\nalpha\nthird\n</>\n\
             delta\n\n</>\nomega\nexisting\n{}00000056</div>\n</>\n",
            crate::ORDER_TAG
        );
        fs::write(&source, &original).unwrap();
        for amb in [false, true] {
            let output = temp
                .path()
                .join(if amb { "bundle.mdx" } else { "plain.mdx" });
            if amb {
                bundle(&source, &output, false).unwrap();
            } else {
                pack_mdx_with_options(&source, &output, "", false).unwrap();
            }
            let file = MdxFile::open(&output).unwrap();
            let keys: Vec<_> = file
                .entries()
                .map(|row| row.unwrap().key().to_owned())
                .collect();
            assert_eq!(
                keys,
                [
                    "alpha", "ALPHA", "alpha", "beta", "delta", "gamma", "omega", "zeta"
                ]
            );
            assert_eq!(file.lookup("beta").unwrap().unwrap().text(), "@@@LINK=zeta");
            assert_eq!(
                file.lookup("gamma").unwrap().unwrap().text(),
                "@@@link=alpha"
            );
            crate::unpack::inspect(&output).unwrap();
            assert_eq!(exported_text(&output), original);
        }
    }

    #[test]
    fn directory_order_uses_sorted_paths_then_rows_and_appends_aliases() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("sources");
        fs::create_dir_all(source.join("01")).unwrap();
        fs::write(source.join("02.txt"), "b\t@@@LINK=z\n").unwrap();
        fs::write(
            source.join("01/first.txt"),
            "\u{feff}z\tlast\r\n头发\t乙\r\n",
        )
        .unwrap();
        let output = temp.path().join("words.mdx");
        pack_mdx_with_options(&source, &output, "", true).unwrap();
        assert_eq!(
            exported_text(&output),
            "z\nlast\n</>\n头发\n乙\n</>\nb\n@@@LINK=z\n</>\n頭髮\n@@@LINK=头发\n</>\n"
        );
    }

    #[test]
    fn all_empty_bodies_round_trip_without_mapping_an_empty_file() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("empty.txt");
        fs::write(&source, "z\t\na\t\n").unwrap();
        let output = source.with_extension("mdx");
        pack_mdx_with_options(&source, &output, "", false).unwrap();
        assert_eq!(exported_text(&output), "z\n\n</>\na\n\n</>\n");
    }

    #[test]
    fn corrupted_order_data_is_rejected_without_publishing_output() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("words.txt");
        fs::write(&source, "z\tlast\na\tfirst\n").unwrap();
        let output = source.with_extension("mdx");
        bundle(&source, &output, false).unwrap();
        let mut bytes = fs::read(&output).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&output, &bytes).unwrap();
        let dest = temp.path().join("result");
        assert!(crate::unpack::inspect(&output).is_err());
        assert!(crate::unpack::unpack(&output, Some(&dest)).is_err());
        assert!(!dest.exists());
    }

    #[test]
    fn streams_oversized_records_between_parallel_batches() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("large.txt");
        let output = source.with_extension("mdx");
        let original = format!(
            "z\nlast\n</>\nm\n{}\n</>\na\nfirst\n</>\n",
            "y".repeat(COPY_BUFFER + 1)
        );
        fs::write(&source, &original).unwrap();
        pack_mdx_with_options(&source, &output, "", false).unwrap();
        assert_eq!(exported_text(&output), original);
    }

    #[test]
    fn bundle_only_publishes_after_resources_are_ready() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("words.txt");
        let output = source.with_extension("mdx");
        let data = temp.path().join("data");
        fs::write(&source, "头发\t正文\n").unwrap();
        fs::create_dir(&data).unwrap();
        assert!(bundle(&source, &output, true).is_err());
        assert!(!output.exists());
        fs::write(data.join("sample.bin"), b"sample").unwrap();
        bundle(&source, &output, true).unwrap();
        assert_eq!(MdxFile::open(&output).unwrap().len(), 2);
        assert_eq!(
            MddFile::open(output.with_extension("mdd")).unwrap().len(),
            1
        );
    }

    #[test]
    fn packs_and_reopens_mdd_without_splitting_large_resources() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("assets");
        fs::create_dir_all(source.join("images")).unwrap();
        let large_resource = (0..RECORD_BLOCK_TARGET * 3 + 17)
            .map(|index| (index % 251) as u8)
            .collect::<Vec<_>>();
        fs::write(source.join("images").join("large.bin"), &large_resource).unwrap();
        fs::write(source.join("empty.css"), []).unwrap();
        fs::write(source.join("plain.txt"), b"resource text").unwrap();
        let output = temporary.path().join("assets.mdd");

        pack_mdd(&source, &output, false, u64::MAX).unwrap();

        let dictionary = MddFile::open_with_options(
            &output,
            &OpenOptions::new().with_checksum_policy(ChecksumPolicy::Verify),
        )
        .unwrap();
        assert_eq!(dictionary.len(), 3);
        let span = dictionary
            .lookup_span("/images/large.bin")
            .unwrap()
            .unwrap();
        let mut decoded = Vec::new();
        span.copy_to(&mut decoded).unwrap();
        assert_eq!(decoded, large_resource);
        let empty = dictionary.lookup_span("/empty.css").unwrap().unwrap();
        assert_eq!(empty.len(), 0);
    }

    #[test]
    fn packs_compact_mdd_with_zlib_record_blocks() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("assets");
        fs::create_dir_all(&source).unwrap();
        let resource = b"compressible resource data ".repeat(4096);
        fs::write(source.join("resource.txt"), &resource).unwrap();
        let output = temporary.path().join("assets-compact.mdd");

        pack_mdd(&source, &output, true, u64::MAX).unwrap();

        let dictionary = MddFile::open_with_options(
            &output,
            &OpenOptions::new().with_checksum_policy(ChecksumPolicy::Verify),
        )
        .unwrap();
        let span = dictionary.lookup_span("/resource.txt").unwrap().unwrap();
        let mut decoded = Vec::new();
        span.copy_to(&mut decoded).unwrap();
        assert_eq!(decoded, resource);
    }

    #[test]
    fn automatic_links_do_not_replace_independent_entries() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("words.txt");
        let output = temporary.path().join("words.mdx");
        fs::write(&source, "发展\t甲\n头发\t乙\n發展\t丙\n").unwrap();
        pack_mdx_with_options(&source, &output, "", true).unwrap();
        let dictionary = MdxFile::open(&output).unwrap();
        assert_eq!(dictionary.len(), 4);
        assert_eq!(
            dictionary.lookup("頭髮").unwrap().unwrap().text(),
            "@@@LINK=头发"
        );
        assert_eq!(dictionary.lookup("發展").unwrap().unwrap().text(), "丙");
    }

    #[test]
    fn packs_tab_separated_mdx_source_and_reopens_it() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("entries.txt");
        fs::write(&source, "zeta\tlast\nalpha\tfirst\n").unwrap();
        let output = temporary.path().join("entries.mdx");

        pack_mdx_with_options(&source, &output, "", false).unwrap();

        let dictionary = MdxFile::open_with_options(
            &output,
            &OpenOptions::new().with_checksum_policy(ChecksumPolicy::Verify),
        )
        .unwrap();
        assert_eq!(dictionary.len(), 2);
        assert_eq!(dictionary.lookup("alpha").unwrap().unwrap().text(), "first");
        assert_eq!(dictionary.lookup("zeta").unwrap().unwrap().text(), "last");
    }

    #[test]
    fn packs_delimited_mdx_with_multiline_bodies_and_reopens_it() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("entries.txt");
        fs::write(&source, "first\nline one\nline two\n</>\nsecond\n</>\n").unwrap();
        let output = temporary.path().join("entries.mdx");

        pack_mdx_with_options(&source, &output, "", false).unwrap();

        let dictionary = MdxFile::open(&output).unwrap();
        assert_eq!(
            dictionary.lookup("first").unwrap().unwrap().text(),
            "line one\nline two"
        );
        assert_eq!(dictionary.lookup("second").unwrap().unwrap().text(), "");
    }

    #[test]
    fn keeps_a_large_mdx_entry_inside_one_record_block() {
        let temporary = tempfile::tempdir().unwrap();
        let source = temporary.path().join("large.txt");
        let body = "A".repeat(RECORD_BLOCK_TARGET * 4 + 19);
        fs::write(&source, format!("large\t{body}\n")).unwrap();
        let output = temporary.path().join("large.mdx");

        pack_mdx_with_options(&source, &output, "", false).unwrap();

        let dictionary = MdxFile::open(&output).unwrap();
        assert_eq!(dictionary.lookup("large").unwrap().unwrap().text(), body);
    }

    #[test]
    fn record_groups_keep_each_entry_inside_one_block() {
        let groups = plan_record_groups([12, 70_000, 25, 40_000]).unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!((groups[0].start, groups[0].end), (0, 1));
        assert_eq!(groups[0].decompressed_size, 12);
        assert_eq!((groups[1].start, groups[1].end), (1, 2));
        assert_eq!(groups[1].decompressed_size, 70_000);
        assert_eq!((groups[2].start, groups[2].end), (2, 4));
        assert_eq!(groups[2].decompressed_size, 40_025);
    }
}
