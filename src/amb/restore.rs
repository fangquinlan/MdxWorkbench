use super::*;
use crate::unpack;
use regex::Regex;
use std::collections::{HashMap, HashSet};

fn find_mdx(source: &Path) -> AppResult<PathBuf> {
    if source.is_file() {
        return Ok(source.to_owned());
    }
    let mut files = vec![];
    for item in fs::read_dir(source)? {
        let path = item?.path();
        if path.is_file()
            && path
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("mdx"))
        {
            files.push(path)
        }
    }
    if files.len() != 1 {
        return Err("请选择一个 MDX 文件，或只含一个 MDX 的目录".into());
    }
    Ok(files.pop().unwrap())
}
fn numbers(values: &[usize], multi: bool) -> toml::Value {
    if multi {
        toml::Value::Array(values.iter().map(|&n| (n as i64).into()).collect())
    } else {
        (values[0] as i64).into()
    }
}
fn page_number(v: usize, page: i64) -> String {
    if page == 0 {
        String::new()
    } else if v == 1 {
        page.to_string()
    } else {
        format!("[{v}]{page}")
    }
}

struct Marker {
    order: u64,
    label: String,
    body: String,
    volume: usize,
}

fn write_indices(
    dest: &Path,
    rows: &mut [Marker],
    kind: char,
    volumes: Option<usize>,
    cfg: &mut toml::Table,
) -> AppResult<()> {
    rows.sort_by_key(|r| r.order);
    let mut roots: Vec<_> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| r.label.starts_with("【L0】") && r.body.is_empty())
        .map(|(i, _)| i)
        .collect();
    // Older AMB versions wrote volume 1 on every D marker, even for separate volumes.
    let split = volumes == Some(roots.len())
        && roots.first() == Some(&0)
        && roots.windows(2).all(|pair| pair[1] > pair[0] + 1)
        && roots.last().is_some_and(|last| last + 1 < rows.len())
        && rows
            .iter()
            .filter(|r| r.label.starts_with("【L0】"))
            .count()
            == roots.len()
        && matches!(kind, 'B' | 'D');
    if split {
        roots.push(rows.len());
        let mut names = vec![];
        for (i, pair) in roots.windows(2).enumerate() {
            let vol = i + 1;
            names.push(toml::Value::String(
                rows[pair[0]].label.trim_start_matches("【L0】").to_owned(),
            ));
            let mut out = BufWriter::new(fs::File::create(
                dest.join(format!("index_all_{vol:02}.txt")),
            )?);
            for row in &rows[pair[0] + 1..pair[1]] {
                if let Some((level, title)) = row
                    .label
                    .strip_prefix("【L")
                    .and_then(|s| s.split_once('】'))
                {
                    let level = level
                        .parse::<usize>()?
                        .checked_sub(1)
                        .ok_or("卷内章节层级无效")?;
                    write!(out, "【L{level}】{title}")?;
                } else {
                    write!(out, "{}", row.label)?;
                }
                if kind == 'B' && !row.body.is_empty() && row.volume != vol {
                    write!(out, "\t[{}]", row.volume)?;
                } else {
                    write!(out, "\t")?;
                }
                writeln!(out, "{}", row.body)?;
            }
            out.flush()?;
        }
        cfg["global"]
            .as_table_mut()
            .unwrap()
            .insert("vol_names".into(), names.into());
    } else {
        let filename = if kind == 'C' {
            "index.txt"
        } else {
            "index_all.txt"
        };
        let mut out = BufWriter::new(fs::File::create(dest.join(filename))?);
        for row in rows {
            write!(out, "{}\t", row.label)?;
            if kind == 'B' && row.volume > 1 {
                write!(out, "[{}]", row.volume)?;
            }
            writeln!(out, "{}", row.body)?;
        }
        out.flush()?;
    }
    Ok(())
}
fn write_toc(
    dest: &Path,
    tocs: BTreeMap<usize, String>,
    links: &mut HashMap<String, (usize, i64)>,
    chapters: &mut HashMap<String, Option<String>>,
    cfg: &mut toml::Table,
) -> AppResult<bool> {
    let item = Regex::new(r#"(?m)^(\t*)<li>(?:<a href="entry://([^"]+)">([^<]+)</a>|([^<]+))"#)?;
    let mut found = false;
    let mut names = vec![];
    for (v, html) in tocs {
        if v == 0 && html.contains("entry://TOC_") {
            continue;
        }
        let mut content = String::new();
        for c in item.captures_iter(&html) {
            content.push_str(&c[1]);
            if let Some(key) = c.get(2) {
                register_chapter(chapters, &c[3], key.as_str());
                let &(vol, n) = links
                    .get(key.as_str())
                    .ok_or_else(|| format!("目录目标缺失：{}", key.as_str()))?;
                content.push_str(&format!(
                    "{}\t{}",
                    &c[3],
                    page_number(if v == vol { 1 } else { vol }, n)
                ));
            } else {
                content.push_str(&c[4])
            }
            content.push('\n');
        }
        for c in item.captures_iter(&html) {
            if let Some(k) = c.get(2) {
                links.remove(k.as_str());
            }
        }
        if !content.is_empty() {
            let file = if v == 0 {
                "toc.txt".into()
            } else {
                format!("toc_{v:02}.txt")
            };
            fs::write(dest.join(file), content)?;
            found = true;
        }
        if v > 0
            && let Some((_, suffix)) = html.split_once("分目录（")
            && let Some((name, _)) = suffix.split_once("）</div>")
        {
            names.resize(v, toml::Value::String(String::new()));
            names[v - 1] = name.into();
        }
    }
    if !names.is_empty() {
        if let Some(count) = cfg["template"]["a"]["body_start"].as_array().map(Vec::len) {
            names.resize(count, "".into())
        }
        cfg["global"]
            .as_table_mut()
            .unwrap()
            .insert("vol_names".into(), names.into());
    }
    Ok(found)
}

fn register_chapter(chapters: &mut HashMap<String, Option<String>>, title: &str, key: &str) {
    let found = chapters
        .entry(title.into())
        .or_insert_with(|| Some(key.into()));
    if found.as_deref() != Some(key) {
        *found = None;
    }
}

pub fn restore(source: &Path, output: Option<PathBuf>) -> AppResult<()> {
    let mdx = find_mdx(source)?;
    let file = mdictlib::MdxFile::open_with_options(&mdx, &unpack::open_options())?;
    let description = file.header().description().unwrap_or_default();
    let signature = Regex::new(
        r"(?i)<div><br/>([^<>]+?), built with AutoMdxBuilder[^<>]*?based on template ([A-D])(?: in (\d+) volumes)?\.<br/></div>",
    )?;
    let caps = signature
        .captures_iter(description)
        .last()
        .ok_or("未识别到 AMB 模板签名，普通词典请用解包功能")?;
    let name = &caps[1];
    let kind = caps[2].to_ascii_uppercase().chars().next().unwrap();
    let multi = caps.get(3).is_some();
    let count = if multi { caps[3].parse()? } else { 1 };
    if !(1..=9999).contains(&count) {
        return Err("卷数无效".into());
    }
    let stem = mdx.file_stem().unwrap().to_string_lossy();
    let target = output.unwrap_or_else(|| source.with_file_name(format!("{stem}_amb")));
    stage(&target, |dest| {
        fs::create_dir(dest)?;
        let mut info = description.to_owned();
        info.replace_range(caps.get(0).unwrap().range(), "");
        if !info.trim().is_empty() {
            fs::write(dest.join("info.html"), info.trim())?
        }
        let sheet = Regex::new(r#"(?i)href="/?([^/\\:"]+)\.css""#)?;
        let marker = Regex::new(
            r#"<div class="index(?:-all)?" style="display:none;">(\d+)\|([^\r\n]*?)</div>"#,
        )?;
        let nav =
            Regex::new(r#"<span class="navi-item"><a href="entry://([^"]+)">([^<]+)</a></span>"#)?;
        let mut abbr = String::new();
        let mut starts = vec![1; count];
        let mut ends = vec![0; count];
        let mut heading = false;
        let mut indices = vec![];
        let mut links = vec![];
        let mut toc = BTreeMap::new();
        let mut nav_items = vec![];
        let mut automatic = HashSet::new();
        let mut chapters = HashMap::new();
        let mut page_pattern = None;
        let positions = crate::order::read(&file)?;
        for (physical, item) in file.entries().enumerate() {
            let item = item?;
            let key = item.key();
            let html = item.text().trim();
            if let Some(link) = html.strip_prefix("@@@LINK=") {
                let source = positions.as_ref().map_or(physical, |rows| rows[physical]);
                links.push((source, key.to_owned(), link.trim().to_owned()));
                continue;
            }
            if abbr.is_empty()
                && let Some(c) = sheet.captures(html)
            {
                abbr = c[1].to_uppercase();
                check_name(&abbr)?;
                page_pattern = Some(Regex::new(&format!(
                    r"^{}(?:\[(\d+)\])?_([AB])(-?\d+)$",
                    regex::escape(&abbr)
                ))?);
            }
            if matches!(kind, 'A' | 'B')
                && html.contains("<div class=\"main-img\">")
                && !html.contains("<div class=\"index-all\"")
                && let Some(c) = page_pattern.as_ref().and_then(|p| p.captures(key))
            {
                let vol = c.get(1).map_or(Ok(1), |m| m.as_str().parse::<usize>())?;
                if !(1..=count).contains(&vol) {
                    return Err(format!("页键卷号无效：{key}").into());
                }
                let n = c[3].parse::<u32>()? as usize;
                if &c[2] == "A" {
                    starts[vol - 1] = starts[vol - 1].max(n + 1)
                } else if html.contains("class=\"left\"") {
                    ends[vol - 1] = ends[vol - 1].max(n)
                }
                if kind == 'A' && nav_items.is_empty() {
                    let top = html.split("<div class=\"bottom-navi\">").next().unwrap();
                    for cap in nav.captures_iter(top) {
                        if let Some(value) = cap[1].strip_prefix(&abbr)
                            && let Some((volume, title)) = value.split_once('_')
                        {
                            let mut link = toml::Table::new();
                            link.insert("a".into(), cap[2].into());
                            link.insert("ref".into(), format!("{volume}{title}").into());
                            nav_items.push(toml::Value::Table(link));
                        }
                    }
                }
            }
            if kind == 'A'
                && let Some(suffix) = key.strip_prefix(&format!("TOC_{abbr}"))
            {
                let v = if suffix.is_empty() {
                    0
                } else {
                    suffix.trim_matches(['[', ']']).parse()?
                };
                if v > count {
                    return Err("分目录卷号超出范围".into());
                }
                toc.insert(v, html.to_owned());
            }
            if let Some(c) = marker.captures(html) {
                let order = c[1].parse::<u64>()?;
                let (title, body, volume) = if kind == 'B' {
                    let (rest, n) = c[2].rsplit_once('|').ok_or("页码标记不完整")?;
                    let (label, vol) = rest.rsplit_once('|').ok_or("卷号标记不完整")?;
                    (label, page_number(1, n.parse()?), vol.parse()?)
                } else {
                    let (label, vol) = if kind == 'D' {
                        let (label, vol) = c[2].rsplit_once('|').ok_or("章节标记不完整")?;
                        (label, vol.parse()?)
                    } else {
                        (&c[2], 1)
                    };
                    heading |= html.contains("<div class=\"entry-headword\">");
                    let body = html
                        .split_once("<div class=\"entry-body\">")
                        .and_then(|(_, tail)| tail.lines().next())
                        .and_then(|line| line.strip_suffix("</div>"))
                        .unwrap_or("");
                    (label, body.to_owned(), vol)
                };
                if !(1..=count).contains(&volume) {
                    return Err(format!("索引卷号无效：{key}").into());
                }
                if kind != 'C'
                    && let Some((level, word)) =
                        title.strip_prefix("【L").and_then(|s| s.split_once('】'))
                {
                    register_chapter(&mut chapters, word, key);
                    if level.parse::<usize>()? > usize::from(multi) {
                        automatic.insert((word.to_owned(), key.to_owned()));
                    }
                }
                indices.push(Marker {
                    order,
                    label: title.to_owned(),
                    body,
                    volume,
                });
            }
        }
        let mut cfg = config(name, &abbr, kind)?;
        cfg["global"]["multi_volume"] = multi.into();
        let label = kind.to_ascii_lowercase().to_string();
        if matches!(kind, 'A' | 'B') {
            cfg["template"][&label]["body_start"] = numbers(&starts, multi);
            if ends.iter().any(|&n| n > 0) {
                cfg["template"][&label]["auto_split_columns"] = 2.into();
                cfg["template"][&label]["body_end_page"] = numbers(&ends, multi);
            }
            if !nav_items.is_empty() {
                cfg["template"]["a"]
                    .as_table_mut()
                    .unwrap()
                    .insert("navi_items".into(), nav_items.into());
            }
        } else {
            cfg["template"][&label]["add_headwords"] = heading.into()
        }
        let mut pages = HashMap::new();
        let mut aliases = vec![];
        let mut extra = vec![];
        if positions.is_some() {
            links.sort_unstable_by_key(|(source, _, _)| *source);
        }
        for (_, key, link) in links {
            if matches!(kind, 'A' | 'B')
                && let Some(c) = page_pattern.as_ref().and_then(|p| p.captures(&link))
            {
                let vol = c.get(1).map_or(Ok(1), |m| m.as_str().parse::<usize>())?;
                if !(1..=count).contains(&vol) {
                    return Err("跳转卷号超出范围".into());
                }
                let n = c[3].parse::<i64>()?
                    - if &c[2] == "A" {
                        starts[vol - 1] as i64
                    } else {
                        0
                    };
                pages.insert(key.clone(), (vol, n));
                extra.push((vol, n, key));
            } else if !automatic.contains(&(key.clone(), link.clone())) {
                aliases.push((key, link));
            }
        }
        let has_toc = write_toc(dest, toc, &mut pages, &mut chapters, &mut cfg)?;
        extra.retain(|(_, _, key)| pages.contains_key(key));
        if !extra.is_empty() {
            if positions.is_none() {
                extra.sort();
            }
            let mut file = BufWriter::new(fs::File::create(dest.join("index.txt"))?);
            for (v, n, key) in &extra {
                writeln!(file, "{key}\t{}", page_number(*v, *n))?
            }
            file.flush()?;
            if kind == 'B' {
                cfg["template"]["b"]["add_extra_index"] = true.into()
            }
        }
        if !indices.is_empty() {
            write_indices(dest, &mut indices, kind, multi.then_some(count), &mut cfg)?;
        } else if kind != 'A' || (!has_toc && extra.is_empty()) {
            return Err("未找到有效的 AMB 索引或目录".into());
        }
        if !aliases.is_empty() {
            let mut syns = BufWriter::new(fs::File::create(dest.join("syns.txt"))?);
            for (key, link) in aliases {
                // Legacy AMB sometimes linked a variant to a display title instead of the MDX key.
                let target = match chapters.get(&link) {
                    Some(Some(actual)) if file.lookup(&link)?.is_none() => actual,
                    _ => &link,
                };
                writeln!(syns, "{key}\t{target}")?;
            }
            syns.flush()?;
        }
        fs::write(dest.join("build.toml"), toml::to_string_pretty(&cfg)?)?;
        let image = matches!(kind, 'A' | 'B');
        if let Some(mdd) = [mdx.with_extension("mdd"), mdx.with_extension("1.mdd")]
            .into_iter()
            .find(|p| p.is_file())
        {
            let root = dest.join(if image { "imgs" } else { "data" });
            unpack::unpack(&mdd, Some(&root))?;
            fs::rename(root.join("_MdxWorkbench"), dest.join("_MdxWorkbench"))?;
        } else if image {
            eprintln!("缺少同名 MDD，仅还原文本材料。")
        }
        Ok(())
    })
}
