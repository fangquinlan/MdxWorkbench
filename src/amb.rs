mod html;
mod restore;
#[cfg(test)]
mod tests;
pub use restore::restore;

use crate::{
    AppResult,
    index::{self, Kind, Row},
    native::{stage, text},
    pack,
};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
struct Global {
    templ_choice: char,
    name: String,
    name_abbr: String,
    #[serde(default)]
    simp_trad_flg: bool,
    #[serde(default)]
    multi_volume: bool,
    #[serde(default)]
    vol_names: Vec<String>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Pages {
    One(usize),
    Many(Vec<usize>),
}
#[derive(Deserialize)]
struct Nav {
    a: String,
    #[serde(default)]
    r#ref: String,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Options {
    body_start: Option<Pages>,
    body_end_page: Option<Pages>,
    auto_split_columns: Option<u8>,
    navi_items: Vec<Nav>,
    add_extra_index: bool,
    add_headwords: Option<bool>,
}
#[derive(Deserialize)]
struct Build {
    global: Global,
    #[serde(default)]
    template: BTreeMap<String, Options>,
}

pub struct Book {
    pub base: PathBuf,
    pub name: String,
    pub starts: Vec<usize>,
    abbr: String,
    kind: char,
    multi: bool,
    names: Vec<String>,
    ends: Vec<usize>,
    simp: bool,
    options: Options,
}

fn check_name(s: &str) -> AppResult<()> {
    let first = s
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(
        first.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        first.strip_prefix(prefix).is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if s.trim().is_empty()
        || s.ends_with([' ', '.'])
        || reserved
        || s.chars()
            .any(|c| c.is_control() || r#"<>:"/\|?*"#.contains(c))
    {
        return Err(format!("书名或缩写不能用作文件名：{s}").into());
    }
    Ok(())
}

pub fn config(name: &str, abbr: &str, kind: char) -> AppResult<toml::Table> {
    check_name(name)?;
    check_name(abbr)?;
    let mut cfg: toml::Table = toml::from_str(include_str!("../vendor/amb/lib/build.toml"))?;
    cfg["global"]["name"] = name.into();
    cfg["global"]["name_abbr"] = abbr.into();
    cfg["global"]["templ_choice"] = kind.to_string().into();
    Ok(cfg)
}

pub fn prepare(dest: &Path, name: &str, abbr: &str, start: usize, toc: &str) -> AppResult<()> {
    let mut cfg = config(name, abbr, 'A')?;
    cfg["template"]["a"]["body_start"] = (start as i64).into();
    fs::write(dest.join("build.toml"), toml::to_string_pretty(&cfg)?)?;
    fs::write(
        dest.join("toc.txt"),
        if toc.trim().is_empty() {
            format!("{name}\t1\n")
        } else {
            toc.into()
        },
    )?;
    Ok(())
}

impl Book {
    pub fn load(source: &Path) -> AppResult<Self> {
        let file = if source.is_dir() {
            source.join("build.toml")
        } else {
            source.to_owned()
        };
        let Build {
            global: g,
            mut template,
        } = toml::from_str(&text(&file)?)?;
        let kind = g.templ_choice.to_ascii_uppercase();
        if !matches!(kind, 'A'..='D') {
            return Err("模板须为 A/B/C/D".into());
        }
        check_name(&g.name)?;
        check_name(&g.name_abbr)?;
        let mut options = template
            .remove(&kind.to_ascii_lowercase().to_string())
            .unwrap_or_default();
        let starts = match options.body_start.take() {
            Some(Pages::One(n)) => vec![n],
            Some(Pages::Many(v)) => v,
            None if matches!(kind, 'A' | 'B') => return Err("缺少 body_start".into()),
            None => vec![1],
        };
        if starts.contains(&0)
            || starts.is_empty()
            || starts.len() > 9999
            || (!g.multi_volume && starts.len() != 1)
        {
            return Err("请检查 body_start 正整数列表与 multi_volume".into());
        }
        if g.multi_volume
            && matches!(kind, 'A' | 'B')
            && !g.vol_names.is_empty()
            && g.vol_names.len() != starts.len()
        {
            return Err("vol_names 和 body_start 卷数不同".into());
        }
        let mut ends = match options.body_end_page.take() {
            Some(Pages::One(n)) => vec![n; starts.len()],
            Some(Pages::Many(v)) => v,
            None => vec![],
        };
        if ends.len() > starts.len() || !matches!(options.auto_split_columns, None | Some(1 | 2)) {
            return Err("请检查 body_end_page 和 auto_split_columns".into());
        }
        ends.resize(starts.len(), 99999);
        Ok(Self {
            base: file.parent().ok_or("无效配置路径")?.to_owned(),
            name: g.name,
            starts,
            abbr: g.name_abbr.to_uppercase(),
            kind,
            multi: g.multi_volume,
            names: g.vol_names,
            ends,
            simp: g.simp_trad_flg,
            options,
        })
    }
    fn prefix(&self, vol: usize) -> String {
        if self.multi {
            format!("{}[{vol:02}]", self.abbr)
        } else {
            self.abbr.clone()
        }
    }
    fn volume_name(&self, vol: usize, path: &Path) -> String {
        self.names
            .get(vol - 1)
            .filter(|s| !s.is_empty())
            .cloned()
            .or_else(|| {
                path.file_stem()?
                    .to_str()?
                    .rsplit_once('_')
                    .filter(|(_, s)| s.parse::<usize>().is_err())
                    .map(|(_, s)| s.to_owned())
            })
            .unwrap_or_else(|| format!("第{vol:02}卷"))
    }
    fn inputs(&self, stem: &str) -> AppResult<BTreeMap<usize, PathBuf>> {
        let single = self.base.join(format!("{stem}.txt"));
        if single.is_file() {
            return Ok(BTreeMap::from([(0, single)]));
        }
        let mut inputs = BTreeMap::new();
        if self.multi {
            let pattern = regex::Regex::new(&format!(r"(?i)^{stem}_(\d+)(?:_.*)?\.txt$"))?;
            for file in fs::read_dir(&self.base)? {
                let file = file?;
                if let Some(c) = pattern.captures(&file.file_name().to_string_lossy()) {
                    let v = c[1].parse::<usize>()?;
                    if v == 0
                        || v > 9999
                        || (self.kind != 'D' && v > self.starts.len())
                        || inputs.insert(v, file.path()).is_some()
                    {
                        return Err(format!("{stem} 分卷号无效或重复：{v}").into());
                    }
                }
            }
        }
        Ok(inputs)
    }
    fn read_set(&self, stem: &str, kind: Kind) -> AppResult<Vec<Row>> {
        let mut rows = vec![];
        for (v, path) in self.inputs(stem)? {
            let mut items = index::read(&path, kind, v.max(1))?;
            if kind == Kind::Toc && stem == "toc_all" {
                index::infer_entries(&mut items)
            }
            if v > 0 && stem.ends_with("_all") {
                rows.push(Row {
                    title: self.volume_name(v, &path),
                    level: 0,
                    chapter: true,
                    vol: v,
                    page: 0,
                    body: String::new(),
                });
                for item in &mut items {
                    item.level += 1;
                }
            }
            rows.extend(items);
        }
        Ok(rows)
    }
    pub fn contents(&self) -> AppResult<Vec<Row>> {
        if self.kind == 'A' {
            let toc = self.read_set("toc", Kind::Toc)?;
            if !toc.is_empty() {
                return Ok(toc);
            }
        }
        let all = self.read_set(
            "index_all",
            if self.kind == 'D' {
                Kind::TextAll
            } else {
                Kind::All
            },
        )?;
        if all.is_empty() && self.kind != 'D' {
            return self.read_set("toc_all", Kind::Toc);
        }
        Ok(all)
    }
    pub fn images(&self) -> AppResult<Vec<Vec<PathBuf>>> {
        if !matches!(self.kind, 'A' | 'B') {
            return Err("需要图像模板 A/B".into());
        }
        let root = self.base.join("imgs");
        let mut dirs = BTreeMap::new();
        if self.multi {
            let pattern = regex::Regex::new(r"(?i)^vol_(\d+)")?;
            for item in fs::read_dir(&root)? {
                let item = item?;
                if item.file_type()?.is_dir()
                    && let Some(c) = pattern.captures(&item.file_name().to_string_lossy())
                {
                    let v = c[1].parse::<usize>()?;
                    if dirs.insert(v, item.path()).is_some() {
                        return Err(format!("卷目录重复：{v}").into());
                    }
                }
            }
            if dirs.keys().copied().ne(1..=self.starts.len()) {
                return Err("imgs/vol_01 等卷目录与 body_start 不一致".into());
            }
        } else {
            dirs.insert(1, root);
        }
        dirs.into_iter()
            .map(|(v, path)| {
                let files = images(&path, false)?;
                if self.starts[v - 1] > files.len() {
                    return Err(format!("第 {v} 卷正文起始页超出范围").into());
                }
                Ok(files)
            })
            .collect()
    }
}

pub fn images(root: &Path, pdg: bool) -> AppResult<Vec<PathBuf>> {
    let mut files = vec![];
    for item in fs::read_dir(root).map_err(|e| format!("{}: {e}", root.display()))? {
        let item = item?;
        let path = item.path();
        let ext = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if item.file_type()?.is_file()
            && (matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "jp2" | "png" | "gif" | "bmp" | "tif" | "tiff" | "webp"
            ) || (pdg && ext == "pdg"))
        {
            files.push(path)
        }
    }
    if files.is_empty() {
        return Err(format!("未找到图片：{}", root.display()).into());
    }
    let digits = regex::Regex::new("[0-9]+")?;
    files.sort_by_cached_key(|p| {
        let name = p.file_name().unwrap().to_string_lossy().to_lowercase();
        let key = digits
            .replace_all(&name, |c: &regex::Captures| format!("{:0>24}", &c[0]))
            .into_owned();
        (key, name)
    });
    Ok(files)
}

pub fn build(source: &Path, output: Option<PathBuf>) -> AppResult<()> {
    let book = Book::load(source)?;
    let target = output.unwrap_or_else(|| source.with_file_name(format!("{}_mdict", book.name)));
    let resource = book.base.join(if matches!(book.kind, 'A' | 'B') {
        "imgs"
    } else {
        "data"
    });
    if resource.try_exists()? {
        let root = resource.canonicalize()?;
        for ancestor in target.ancestors().skip(1) {
            if ancestor.try_exists()? {
                if ancestor.canonicalize()?.starts_with(&root) {
                    return Err(
                        format!("输出目录不能放在资源目录内：{}", resource.display()).into(),
                    );
                }
                break;
            }
        }
    }
    stage(&target, |dest| {
        fs::create_dir(dest)?;
        let scratch = tempfile::tempdir_in(dest.parent().unwrap())?;
        let txt = scratch.path().join(format!("{}.txt", book.name));
        let mut writer = BufWriter::new(fs::File::create(&txt)?);
        let (data, volumes) = html::generate(&book, scratch.path(), &mut writer)?;
        writer.flush()?;
        drop(writer);
        let css = match book.kind {
            'A' => include_str!("../vendor/amb/lib/atmpl.css"),
            'B' => include_str!("../vendor/amb/lib/btmpl.css"),
            'C' => include_str!("../vendor/amb/lib/ctmpl.css"),
            _ => include_str!("../vendor/amb/lib/dtmpl.css"),
        };
        let css = if book.options.auto_split_columns == Some(2) {
            css.replace(
                "/*<insert_css: auto_split>*/",
                include_str!("../vendor/amb/lib/auto_split_2.css"),
            )
        } else {
            css.into()
        };
        fs::write(dest.join(format!("{}.css", book.abbr.to_lowercase())), css)?;
        let info = book.base.join("info.html");
        let description = if info.is_file() {
            text(&info)?
        } else {
            String::new()
        };
        let count = if book.multi {
            format!(" in {volumes} volumes")
        } else {
            String::new()
        };
        let date = chrono::Local::now().format("%Y/%m/%d");
        let info = format!(
            "{}\n<div><br/>{}, built with AutoMdxBuilder 1.6 on {date}, based on template {}{count}.<br/></div>\n",
            description.trim_end(),
            book.name,
            book.kind
        );
        pack::pack_mdx_with_options(&txt, &dest.join(format!("{}.mdx", book.name)), &info, false)?;
        if data.is_dir() && fs::read_dir(&data)?.next().transpose()?.is_some() {
            pack::pack_mdd(
                &data,
                &dest.join(format!("{}.mdd", book.name)),
                false,
                pack::DEFAULT_VOLUME_BYTES,
            )?;
        }
        Ok(())
    })
}
