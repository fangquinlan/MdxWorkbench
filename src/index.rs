use crate::{
    AppResult,
    native::{save, text},
};
use std::{
    collections::HashSet,
    fmt::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
pub struct Row {
    pub title: String,
    pub level: usize,
    pub chapter: bool,
    pub vol: usize,
    pub page: i32,
    pub body: String,
}
impl Row {
    pub fn label(&self) -> String {
        if self.chapter {
            format!("【L{}】{}", self.level, self.title)
        } else {
            self.title.clone()
        }
    }
    pub fn number(&self) -> String {
        match (self.vol, self.page) {
            (_, 0) => String::new(),
            (1, n) => n.to_string(),
            (v, n) => format!("[{v}]{n}"),
        }
    }
    pub fn physical(&self, starts: &[usize], lengths: &[usize]) -> AppResult<usize> {
        let v = self.vol.checked_sub(1).ok_or("卷号从 1 开始")?;
        let start = *starts
            .get(v)
            .ok_or_else(|| format!("{}：卷号超出范围", self.title))?;
        let local = start as i64 + self.page as i64 - i64::from(self.page > 0);
        if self.page == 0 || local < 1 || local > lengths[v] as i64 {
            return Err(format!("{}：页码 {} 超出图像范围", self.title, self.number()).into());
        }
        Ok(lengths[..v].iter().sum::<usize>() + local as usize - 1)
    }
}

#[derive(PartialEq, Clone, Copy)]
pub enum Kind {
    Toc,
    Index,
    All,
    Text,
    TextAll,
}

pub fn read(path: &Path, kind: Kind, vol: usize) -> AppResult<Vec<Row>> {
    let rows = read_optional(path, kind, vol)?;
    if rows.is_empty() {
        return Err(format!("文件为空：{}", path.display()).into());
    }
    Ok(rows)
}

pub fn read_optional(path: &Path, kind: Kind, vol: usize) -> AppResult<Vec<Row>> {
    let mut rows = Vec::new();
    let mut depth = 0;
    for (n, line) in text(path)?.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let error = || {
            format!(
                "{} 第 {} 行格式或层级有误：{}",
                path.display(),
                n + 1,
                line.chars().take(60).collect::<String>()
            )
        };
        let line_text = if kind == Kind::Toc {
            line.trim_start_matches('\t')
        } else {
            line
        };
        let (mut title, value) = line_text.split_once('\t').unwrap_or((line_text, ""));
        let mut chapter = kind == Kind::Toc;
        let mut level = line.len() - line_text.len();
        if matches!(kind, Kind::All | Kind::TextAll) {
            if let Some(marked) = title.strip_prefix("【L") {
                let (digits, rest) = marked.split_once('】').ok_or_else(error)?;
                level = digits.parse().map_err(|_| error())?;
                if level > depth {
                    return Err(error().into());
                }
                depth = level + 1;
                chapter = true;
                title = rest;
            } else {
                level = depth;
            }
        }
        if title.is_empty() || (kind == Kind::Toc && level > depth) {
            return Err(error().into());
        }
        if kind == Kind::Toc {
            depth = level + 1
        }
        let mut row = Row {
            title: title.into(),
            level,
            chapter,
            vol,
            page: 0,
            body: String::new(),
        };
        if matches!(kind, Kind::Text | Kind::TextAll) {
            if !chapter && value.is_empty() {
                return Err(error().into());
            }
            row.body = value.to_owned();
        } else {
            let num = if let Some(s) = value.strip_prefix('[') {
                let (digits, rest) = s.split_once(']').ok_or_else(error)?;
                row.vol = digits.parse().map_err(|_| error())?;
                rest
            } else {
                value
            };
            if !num.is_empty() {
                row.page = num.parse().map_err(|_| error())?
            }
            if row.vol == 0 || (!chapter && row.page == 0) {
                return Err(error().into());
            }
        }
        rows.push(row);
    }
    Ok(rows)
}

pub fn infer_entries(rows: &mut [Row]) {
    // The final uninterrupted group of siblings under each expanded heading is an entry list.
    let mut start = None;
    for i in 1..=rows.len() {
        let prev = rows[i - 1].level;
        let next = rows.get(i).map_or(0, |r| r.level);
        if next > prev {
            start = Some(i)
        }
        if next < prev
            && let Some(first) = start.take()
        {
            for row in &mut rows[first..i] {
                row.chapter = false;
                if row.page == 0 {
                    row.page = 1;
                    eprintln!("索引 {} 无页码，使用第 1 页", row.title)
                }
            }
        }
    }
}

pub fn format_rows(rows: &[Row], toc: bool) -> String {
    let mut out = String::new();
    for row in rows {
        if toc {
            out.push_str(&"\t".repeat(row.level));
            out.push_str(&row.title);
            if row.page != 0 {
                out.push('\t');
                out.push_str(&row.number())
            }
            out.push('\n');
        } else {
            writeln!(out, "{}\t{}", row.label(), row.number()).unwrap()
        }
    }
    out
}

pub fn convert(path: &Path, to_index: bool, out: Option<PathBuf>) -> AppResult<()> {
    let (from, to, kind) = if to_index {
        ("toc_all", "index_all", Kind::Toc)
    } else {
        ("index_all", "toc_all", Kind::All)
    };
    let mut rows = read(path, kind, 1)?;
    if to_index {
        infer_entries(&mut rows)
    }
    let name = path.file_name().unwrap().to_string_lossy();
    let target = out.unwrap_or_else(|| {
        path.with_file_name(if name.contains(from) {
            name.replace(from, to)
        } else {
            format!("{to}.txt")
        })
    });
    save(&target, &format_rows(&rows, !to_index))
}

pub fn merge(toc: &Path, index: &Path, out: Option<PathBuf>) -> AppResult<()> {
    let chapters = read(toc, Kind::Toc, 1)?;
    let mut entries = read(index, Kind::Index, 1)?;
    entries.sort_by_key(|r| (r.vol, r.page));
    let mut boundaries = vec![(0, 0); chapters.len()];
    let mut next = (usize::MAX, i32::MAX);
    for (i, row) in chapters.iter().enumerate().rev() {
        if row.page != 0 {
            if (row.vol, row.page) > next {
                return Err(format!("目录页码乱序：{}", row.title).into());
            }
            next = (row.vol, row.page);
        }
        boundaries[i] = next;
    }
    let mut result = Vec::new();
    let mut entries = entries.into_iter().peekable();
    let mut log = String::new();
    for (i, row) in chapters.into_iter().enumerate() {
        let level = row.level;
        let end = boundaries
            .get(i + 1)
            .copied()
            .unwrap_or((usize::MAX, i32::MAX));
        if entries
            .peek()
            .is_some_and(|e| (e.vol, e.page) < end && (e.vol, e.page) <= boundaries[i])
        {
            writeln!(
                log,
                "请检查同页或提前的索引：{}\t{}",
                row.label(),
                row.number()
            )?;
        }
        result.push(row);
        while entries.peek().is_some_and(|e| (e.vol, e.page) < end) {
            let mut item = entries.next().unwrap();
            item.level = level + 1;
            result.push(item);
        }
    }
    let target = out.unwrap_or_else(|| index.with_file_name("index_all.txt"));
    let report = target.with_file_name("_need_checking.log");
    if !log.is_empty() && (report.exists() || report == target) {
        return Err("检查日志已存在或与输出同名".into());
    }
    save(&target, &format_rows(&result, false))?;
    if !log.is_empty()
        && let Err(err) = save(&report, &log)
    {
        std::fs::remove_file(target)?;
        return Err(err);
    }
    Ok(())
}

pub fn expand(path: &Path, min: usize, out: &Path) -> AppResult<()> {
    let mut seen = HashSet::new();
    let mut result = String::new();
    let words = text(path)?;
    for line in words.lines().map(str::trim_end) {
        for part in line.split(['；', '，', '。', '?', '!', ',', '.', ';']) {
            if part != line && part.chars().count() >= min && seen.insert((part, line)) {
                writeln!(result, "{part}\t{line}")?;
            }
        }
    }
    save(out, &result)
}
