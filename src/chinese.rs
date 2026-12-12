use crate::AppResult;
use opencc_fmmseg::OpenCC;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

pub fn convert(source: &Path, mode: &str, output: Option<&Path>) -> AppResult<()> {
    let config = match mode.to_ascii_lowercase().as_str() {
        "t" | "s2t" => "s2t",
        "s" | "t2s" => "t2s",
        "s2tw" => "s2tw",
        "s2twp" => "s2twp",
        "tw2s" => "tw2s",
        "tw2sp" => "tw2sp",
        "s2hk" => "s2hk",
        "hk2s" => "hk2s",
        _ => return Err("请选择 s2t、t2s、s2tw、s2twp、tw2s、tw2sp、s2hk 或 hk2s".into()),
    };
    let suffix = match config {
        "s2t" => "trad",
        "t2s" => "simp",
        other => other,
    };
    let stem = source.file_stem().ok_or("缺少源文件名")?.to_string_lossy();
    let default = source.with_file_name(format!("{stem}_{suffix}.txt"));
    let target = output.unwrap_or(&default);
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut reader = BufReader::new(File::open(source)?);
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let converter = OpenCC::new();
    let mut line = String::new();
    let mut writer = BufWriter::new(temp.as_file_mut());
    while reader.read_line(&mut line)? != 0 {
        writer.write_all(converter.convert(&line, config, false).as_bytes())?;
        line.clear();
    }
    writer.flush()?;
    drop(writer);
    temp.persist_noclobber(target)?;
    println!("转换完成：{}", target.display());
    Ok(())
}

fn headwords(source: &Path) -> AppResult<impl Iterator<Item = std::io::Result<String>>> {
    let mut reader = BufReader::new(File::open(source)?);
    if reader.fill_buf()?.starts_with(b"\xef\xbb\xbf") {
        reader.consume(3);
    }
    Ok(reader
        .lines()
        .filter(|line| !matches!(line, Ok(s) if s.trim().is_empty())))
}

pub fn aliases<'a>(
    words: impl Iterator<Item = &'a str> + Clone + 'a,
) -> impl Iterator<Item = (String, &'a str)> {
    let originals: HashSet<_> = words.clone().collect();
    let mut added = HashSet::new();
    let converter = OpenCC::new();
    words
        .filter(|word| !word.is_ascii())
        .flat_map(move |word| {
            [converter.s2t(word, false), converter.t2s(word, false)]
                .into_iter()
                .map(move |alias| (alias, word))
        })
        .filter(move |(alias, _)| {
            !originals.contains(alias.as_str()) && added.insert(alias.clone())
        })
}

pub fn relinks(source: &Path, output: &Path) -> AppResult<()> {
    let words = headwords(source)?.collect::<Result<Vec<_>, _>>()?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = BufWriter::new(temp.as_file_mut());
    for (alias, word) in aliases(words.iter().map(String::as_str)) {
        writeln!(writer, "{alias}\n@@@LINK={word}\n</>")?;
    }
    writer.flush()?;
    drop(writer);
    temp.persist_noclobber(output)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn converts_phrases_and_preserves_real_headwords() {
        let temp = tempfile::tempdir().unwrap();
        let source = temp.path().join("source.txt");
        let output = temp.path().join("converted.txt");
        fs::write(&source, "\u{feff}头发、发展\r\n汉语").unwrap();
        convert(&source, "s2t", Some(&output)).unwrap();
        assert_eq!(
            fs::read_to_string(output).unwrap(),
            "\u{feff}頭髮、發展\r\n漢語"
        );
        fs::write(&source, "\u{feff}發展\n发展\n\n头发\n头发\n").unwrap();
        let links = temp.path().join("links.txt");
        relinks(&source, &links).unwrap();
        assert_eq!(
            fs::read_to_string(links).unwrap(),
            "頭髮\n@@@LINK=头发\n</>\n"
        );
    }
}
