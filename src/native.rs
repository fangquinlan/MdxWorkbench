use crate::{AppResult, amb, index, pdf, pdg};
use std::io::Write;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn text(path: &Path) -> AppResult<String> {
    let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.starts_with(&[255, 254]) || bytes.starts_with(&[254, 255]) {
        if bytes.len() % 2 != 0 {
            return Err("UTF-16 文件不完整".into());
        }
        let decode = if bytes[0] == 255 {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        return Ok(String::from_utf16(
            &bytes[2..]
                .chunks_exact(2)
                .map(|b| decode([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )?);
    }
    Ok(String::from_utf8(bytes)?
        .trim_start_matches('\u{feff}')
        .to_owned())
}

pub fn stage(path: &Path, action: impl FnOnce(&Path) -> AppResult<()>) -> AppResult<()> {
    if path.try_exists()? {
        return Err(format!("目标已存在：{}", path.display()).into());
    }
    let parent = path.parent().ok_or("无效输出路径")?;
    fs::create_dir_all(parent)?;
    let temp = tempfile::tempdir_in(parent)?;
    let dest = temp.path().join(path.file_name().ok_or("缺少输出文件名")?);
    action(&dest)?;
    if dest.is_dir() {
        fs::rename(dest, path)?;
    } else {
        if fs::metadata(&dest)?.len() == 0 {
            return Err("结果为空，请检查输入".into());
        }
        tempfile::TempPath::try_from_path(dest)?.persist_noclobber(path)?;
    }
    println!("完成：{}", path.display());
    Ok(())
}

pub fn save(path: &Path, content: &str) -> AppResult<()> {
    stage(path, |tmp| {
        Ok(fs::File::create(tmp)?.write_all(content.as_bytes())?)
    })
}

pub fn run(args: &[String]) -> AppResult<()> {
    let cmd = args[0].as_str();
    let source = std::path::absolute(args.get(1).ok_or("请提供输入路径")?)?;
    if !source.try_exists()? {
        return Err(format!("输入不存在：{}", source.display()).into());
    }
    let mut rest = args[2..].iter();
    let number = match cmd {
        "prepare" if source.is_dir() => 1,
        "expand" | "render" | "prepare" => rest
            .next()
            .map(|s| s.parse::<u32>())
            .transpose()?
            .unwrap_or(if cmd == "expand" { 2 } else { 300 }),
        _ => 1,
    };
    if number == 0 {
        return Err("参数须为正整数".into());
    }
    let second = if matches!(cmd, "merge" | "bookmarks") {
        rest.next().map(PathBuf::from)
    } else {
        None
    };
    let output = rest.next().map(std::path::absolute).transpose()?;
    if rest.next().is_some() {
        return Err("参数过多".into());
    }
    let stem = source
        .file_stem()
        .ok_or("请指定文件或非根目录")?
        .to_string_lossy();
    let named = |suffix: &str| source.with_file_name(format!("{stem}{suffix}"));
    match cmd {
        "build" => amb::build(&source, output),
        "restore" => amb::restore(&source, output),
        "expand" => index::expand(
            &source,
            number as usize,
            &output.unwrap_or_else(|| named("_expanded.txt")),
        ),
        "merge" => index::merge(
            &source,
            &second.unwrap_or_else(|| source.with_file_name("index.txt")),
            output,
        ),
        "toc-to-index" | "index-to-toc" => index::convert(&source, cmd == "toc-to-index", output),
        "prepare" if source.is_dir() => stage(
            &output.unwrap_or_else(|| {
                source.with_file_name(format!(
                    "{}_amb",
                    source.file_name().unwrap().to_string_lossy()
                ))
            }),
            |dest| pdg::prepare(&source, dest),
        ),
        "render" | "prepare" => stage(
            &output.unwrap_or_else(|| named(if cmd == "prepare" { "_amb" } else { "_pages" })),
            |dest| pdf::render(&source, dest, number, cmd == "prepare"),
        ),
        "extract-images" => stage(&output.unwrap_or_else(|| named("_images")), |dest| {
            pdf::extract(&source, dest)
        }),
        "images-to-pdf" | "to-pdf" => pdf::compose(&source, output, cmd == "to-pdf"),
        "bookmarks" => match second {
            Some(toc) => stage(
                &output.unwrap_or_else(|| named("_bookmarked.pdf")),
                |dest| pdf::import(&source, &toc, dest),
            ),
            None => save(&named("_toc.txt"), &pdf::outline(&source)?),
        },
        _ => Err("未知命令".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_preserves_competing_output_and_discards_failed_work() -> AppResult<()> {
        let root = tempfile::tempdir()?;
        let output = root.path().join("result.txt");
        let result = stage(&output, |tmp| {
            fs::write(tmp, "ours")?;
            fs::write(&output, "theirs")?;
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(text(&output)?, "theirs");
        let dir = root.path().join("pages");
        let result = stage(&dir, |tmp| {
            fs::create_dir(tmp)?;
            fs::write(tmp.join("partial"), "data")?;
            Err("bad page".into())
        });
        assert!(result.is_err());
        assert!(!dir.exists());
        assert_eq!(fs::read_dir(root.path())?.count(), 1);
        Ok(())
    }
}
