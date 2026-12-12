use super::*;
use crate::chinese;
use std::collections::HashSet;

const MIDDLE: &str = r#"<span class="navi-item-middle">&#8197;&#12288;&#8197;</span>"#;

struct Page {
    key: String,
    file: String,
    split: bool,
}
impl Page {
    fn image(&self) -> String {
        let pic = format!(r#"<div class="pic"><img src="/{}"></div>"#, self.file);
        let inner = if self.split {
            format!(r#"<div class="left">{pic}</div><div class="right">{pic}</div>"#)
        } else {
            pic
        };
        format!("<div class=\"main-img\">{inner}</div>\n")
    }
}
fn link_file(from: &Path, to: &Path) -> AppResult<()> {
    if to.try_exists()? {
        return Err(format!("重名资源：{}", to.display()).into());
    }
    if fs::hard_link(from, to).is_err() {
        fs::copy(from, to)?;
    }
    Ok(())
}
fn extra_files(from: &Path, to: &Path, skip: &HashSet<PathBuf>) -> AppResult<()> {
    for file in fs::read_dir(from)? {
        let file = file?;
        if skip.contains(&file.path()) || file.file_name() == "_MdxWorkbench" {
            continue;
        }
        let target = to.join(file.file_name());
        if file.file_type()?.is_dir() {
            fs::create_dir(&target)?;
            extra_files(&file.path(), &target, skip)?;
        } else if file.file_type()?.is_file() {
            link_file(&file.path(), &target)?
        }
    }
    Ok(())
}
fn prepare_pages(book: &Book, root: &Path, index: &[Row]) -> AppResult<(Vec<Page>, Vec<usize>)> {
    let mut pages = vec![];
    let mut lengths = vec![];
    let mut skip = HashSet::new();
    let mut last_entry = vec![None; book.starts.len()];
    for row in index.iter().filter(|r| !r.chapter) {
        let last = last_entry
            .get_mut(row.vol - 1)
            .ok_or_else(|| format!("{}：卷号超出范围", row.title))?;
        *last = Some(last.unwrap_or(0).max(row.page.max(0) as usize));
    }
    fs::create_dir(root)?;
    for (v, files) in book.images()?.into_iter().enumerate() {
        lengths.push(files.len());
        let folder = files[0].parent().unwrap();
        let prefix = book.prefix(v + 1);
        let end = match book.ends[v] {
            99999 => last_entry[v].unwrap_or(if book.kind == 'A' { files.len() } else { 0 }),
            end => end,
        };
        let directory = if book.multi {
            skip.insert(folder.to_owned());
            let name = folder.file_name().unwrap().to_string_lossy();
            fs::create_dir(root.join(name.as_ref()))?;
            format!("{name}/")
        } else {
            String::new()
        };
        for (i, path) in files.into_iter().enumerate() {
            let start = book.starts[v];
            let key = if i + 1 < start {
                format!("{prefix}_A{:06}", i + 1)
            } else {
                format!("{prefix}_B{:06}", i + 2 - start)
            };
            let file = format!(
                "{directory}{key}.{}",
                path.extension().unwrap().to_string_lossy()
            );
            link_file(&path, &root.join(&file))?;
            let split = book.options.auto_split_columns == Some(2)
                && i + 1 >= start
                && i + 2 - start <= end;
            pages.push(Page { key, file, split });
        }
    }
    if book.multi {
        extra_files(&book.base.join("imgs"), root, &skip)?
    }
    Ok((pages, lengths))
}

fn anchor(key: &str, title: &str) -> String {
    format!(r#"<a href="entry://{key}">{title}</a>"#)
}
fn nav_item(key: &str, title: &str) -> String {
    format!(r#"<span class="navi-item">{}</span>"#, anchor(key, title))
}
fn toc_icon(b: &Book) -> String {
    nav_item(&format!("TOC_{}", b.abbr), "🕮")
}
fn css(b: &Book, slash: &str) -> String {
    format!(
        "<link rel=\"stylesheet\" type=\"text/css\" href=\"{slash}{}.css\"/>\n",
        b.abbr.to_lowercase()
    )
}
fn redirect(out: &mut impl Write, key: &str, target: &str) -> AppResult<()> {
    writeln!(out, "{key}\n@@@LINK={target}\n</>")?;
    Ok(())
}
fn plain_body(b: &Book, row: &Row) -> String {
    if row.chapter && row.body.is_empty() {
        return String::new();
    }
    let show = !row.chapter && b.options.add_headwords.unwrap_or(true);
    let head = if show {
        format!("<div class=\"entry-headword\">{}</div>\n", row.title)
    } else {
        String::new()
    };
    let html = ["<p", "<div", "<html", "<body", "<title", "<head"]
        .iter()
        .any(|tag| {
            row.body
                .get(..tag.len())
                .is_some_and(|s| s.eq_ignore_ascii_case(tag))
        });
    let wrap = !html && (show || b.kind == 'C');
    let (start, end) = if wrap { ("<p>", "</p>") } else { ("", "") };
    format!(
        "{head}<div class=\"entry-body\">{start}{}{end}</div>\n",
        row.body
    )
}

fn simple_images(
    b: &Book,
    pages: &[Page],
    lengths: &[usize],
    chapters: &mut BTreeMap<String, String>,
    out: &mut impl Write,
) -> AppResult<()> {
    let inputs = b.inputs("toc")?;
    let mut middle = MIDDLE.to_string();
    if !inputs.is_empty() {
        let mut items = toc_icon(b);
        for item in &b.options.navi_items {
            let name = if item.r#ref.is_empty() {
                &item.a
            } else {
                &item.r#ref
            };
            let (v, title) = if b.multi
                && let Some((vol, title)) = name.strip_prefix('[').and_then(|s| s.split_once(']'))
            {
                (vol.parse()?, title)
            } else {
                (1, name.as_str())
            };
            items.push_str(&nav_item(&format!("{}_{title}", b.prefix(v)), &item.a));
        }
        middle = format!("<span class=\"navi-item-middle\">{items}</span>");
    }
    for (i, page) in pages.iter().enumerate() {
        let mut nav = String::new();
        if i > 0 {
            nav.push_str(&format!(
                r#"<span class="navi-item-left">{}</span>"#,
                anchor(&pages[i - 1].key, "☚&#12288;&#8197;")
            ))
        }
        nav.push_str(&middle);
        if let Some(next) = pages.get(i + 1) {
            nav.push_str(&format!(
                r#"<span class="navi-item-right">{}</span>"#,
                anchor(&next.key, "&#8197;&#12288;☛")
            ))
        }
        writeln!(
            out,
            "{}\n{}<div class=\"top-navi\">{nav}</div>\n{}<div class=\"bottom-navi\">{nav}</div>\n</>",
            page.key,
            css(b, ""),
            page.image()
        )?;
    }
    if !inputs.is_empty() && !inputs.contains_key(&0) {
        writeln!(
            out,
            "TOC_{}\n{}<div class=\"toc-title\">总目录</div>\n<div class=\"toc-text\">\n<ul>",
            b.abbr,
            css(b, "/")
        )?;
        for (&v, path) in &inputs {
            writeln!(
                out,
                "\t<li>{}</li>",
                anchor(&format!("TOC_{}", b.prefix(v)), &b.volume_name(v, path))
            )?;
        }
        writeln!(out, "</ul>\n</div>\n</>")?;
    }
    let mut used_keys = HashSet::new();
    let mut occurrences = BTreeMap::new();
    for (v, path) in inputs {
        let rows = index::read(&path, Kind::Toc, v.max(1))?;
        let mut redirects = Vec::new();
        let (key, title) = if v > 0 {
            (
                b.prefix(v),
                format!("分目录（{}）", b.volume_name(v, &path)),
            )
        } else {
            (
                b.abbr.clone(),
                if b.multi { "总目录" } else { "目录" }.into(),
            )
        };
        writeln!(
            out,
            "TOC_{key}\n{}<div class=\"toc-title\">{title}</div>\n<div class=\"toc-text\">\n<ul>",
            css(b, "/")
        )?;
        for (i, row) in rows.iter().enumerate() {
            let next = rows.get(i + 1).map_or(0, |r| r.level);
            let label = if row.page == 0 {
                row.title.clone()
            } else {
                let base = format!("{}_{}", b.prefix(row.vol), row.title);
                let n = occurrences.entry(base.clone()).or_insert(1usize);
                let mut key = base.clone();
                while !used_keys.insert(key.clone()) {
                    *n += 1;
                    key = format!("{base}_{n}");
                }
                let link = anchor(&key, &row.title);
                redirects.push((row, key));
                link
            };
            let end = if next > row.level {
                "<ul>".into()
            } else {
                format!("</li>{}", "</ul></li>".repeat(row.level - next))
            };
            writeln!(out, "{}<li>{label}{end}", "\t".repeat(row.level))?;
        }
        writeln!(out, "</ul>\n</div>\n</>")?;
        for (row, key) in redirects {
            let page = &pages[row.physical(&b.starts, lengths)?];
            redirect(out, &key, &page.key)?;
            if b.simp {
                chapters.entry(row.title.clone()).or_insert(key);
            }
        }
    }
    Ok(())
}

struct Tree<'a> {
    rows: &'a [Row],
    keys: Vec<String>,
    parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    root: Vec<usize>,
}
impl<'a> Tree<'a> {
    fn new(b: &Book, rows: &'a [Row]) -> Self {
        let mut tree = Self {
            rows,
            keys: vec![],
            parent: vec![],
            children: vec![vec![]; rows.len()],
            root: vec![],
        };
        let mut stack: Vec<usize> = vec![];
        for (i, r) in rows.iter().enumerate() {
            stack.truncate(r.level);
            tree.parent.push(stack.last().copied());
            if let Some(&p) = stack.last() {
                tree.children[p].push(i)
            } else {
                tree.root.push(i)
            }
            if r.chapter {
                stack.push(i);
                tree.keys.push(format!("{}_{}", b.abbr, r.title))
            } else {
                tree.keys.push(r.title.clone())
            }
        }
        tree
    }
    fn list(&self, items: &[usize]) -> String {
        if items.is_empty() {
            return String::new();
        }
        let entries = items.iter().all(|&i| !self.rows[i].chapter);
        let mut html = String::new();
        for &i in items {
            let link = anchor(&self.keys[i], &self.rows[i].title);
            if entries {
                if !html.is_empty() {
                    html.push_str(r#"<span class="sep-list">／</span>"#)
                }
                html.push_str(&link);
            } else {
                html.push_str(&format!("<li>{link}</li>"))
            }
        }
        if entries {
            format!("<p>{html}</p>")
        } else {
            format!("<ul>{html}</ul>")
        }
    }
    fn navigation(&self, b: &Book, i: usize, mark: &str) -> String {
        let mut chain = vec![i];
        while let Some(p) = self.parent[*chain.last().unwrap()] {
            chain.push(p)
        }
        let mut top = format!("<div class=\"top-navi-level\">{}", toc_icon(b));
        for &j in chain.iter().rev() {
            let class = if self.rows[j].chapter {
                "navi-item"
            } else {
                "navi-item-entry"
            };
            let title = format!("{}{}", self.rows[j].title, if j == i { mark } else { "" });
            top.push_str(&format!(
                r#"<span class="sep-navi">»</span><span class="{class}">{}</span>"#,
                anchor(&self.keys[j], &title)
            ));
        }
        top.push_str("</div>\n");
        if !self.children[i].is_empty() {
            top.push_str(&format!(
                "<div class=\"toc-list\">{}</div>\n",
                self.list(&self.children[i])
            ))
        }
        top
    }
}

fn bottom(i: usize, next: usize, len: usize, link: impl Fn(usize) -> String) -> String {
    let mut nav = String::from("<div class=\"bottom-navi\">");
    if i > 0 {
        nav.push_str(&format!(
            r#"<span class="navi-item-left">☚&#8197;{}</span>"#,
            link(i - 1)
        ))
    }
    nav.push_str(MIDDLE);
    if next < len {
        nav.push_str(&format!(
            r#"<span class="navi-item-right">{}&#8197;☛</span>"#,
            link(next)
        ))
    }
    nav.push_str("</div>\n");
    nav
}

fn hierarchical<W: Write>(
    b: &Book,
    rows: &mut Vec<Row>,
    pages: &[Page],
    lengths: &[usize],
    out: &mut W,
) -> AppResult<()> {
    let count = rows.len();
    let mut positions = vec![0; count];
    let mut representatives = vec![None; pages.len()];
    let mut first = 0;
    for (v, &len) in lengths.iter().enumerate() {
        representatives[first] = Some(rows.len());
        rows.push(Row {
            title: b.prefix(v + 1),
            vol: v + 1,
            level: 0,
            chapter: false,
            page: 1,
            body: String::new(),
        });
        positions.push(first);
        first += len;
    }
    if !pages.is_empty() {
        let mut pos = pages.len() - 1;
        for i in (0..count).rev() {
            let row = &rows[i];
            if row.page != 0 {
                pos = row.physical(&b.starts, lengths)?
            }
            positions[i] = pos;
        }
        for i in 0..count {
            if rows[i].page != 0 {
                representatives[positions[i]] = Some(i)
            }
        }
    }
    let mut current = 0;
    let mut start = 0;
    let mut marks = vec![];
    for (i, rep) in representatives.iter().enumerate() {
        if let Some(j) = rep {
            current = *j;
            start = i
        }
        marks.push((
            current,
            if start == i {
                String::new()
            } else {
                format!("[P{}]", i - start + 1)
            },
        ));
    }
    let tree = Tree::new(b, rows);
    let sheet = css(b, "");
    let make_image =
        |out: &mut W, i: usize, pos: usize, empty: bool, mark: &str| -> AppResult<()> {
            let nav = tree.navigation(b, i, mark);
            let img = if empty {
                String::new()
            } else {
                pages[pos].image()
            };
            let foot = bottom(pos, pos + usize::from(!empty), pages.len(), |n| {
                let (j, suffix) = &marks[n];
                anchor(&pages[n].key, &format!("{}{suffix}", rows[*j].title))
            });
            writeln!(out, "{nav}{img}{foot}</>")?;
            Ok(())
        };
    for i in (count..rows.len()).chain(0..count) {
        let row = &rows[i];
        write!(out, "{}\n{sheet}", tree.keys[i])?;
        if i < count {
            let page = if b.kind == 'B' {
                format!("|{}", row.page)
            } else {
                String::new()
            };
            writeln!(
                out,
                "<div class=\"index-all\" style=\"display:none;\">{:010}|{}|{}{page}</div>",
                i + 1,
                row.label(),
                row.vol
            )?;
        }
        if b.kind == 'B' {
            make_image(out, i, positions[i], row.page == 0, "")?
        } else {
            let foot = bottom(i, i + 1, count, |n| anchor(&tree.keys[n], &rows[n].title));
            writeln!(
                out,
                "{}{}{foot}</>",
                tree.navigation(b, i, ""),
                plain_body(b, row)
            )?;
        }
    }
    let top = tree
        .root
        .iter()
        .copied()
        .filter(|&i| i < count)
        .collect::<Vec<_>>();
    writeln!(
        out,
        "TOC_{}\n{sheet}<div class=\"top-navi-level\">{}</div>\n<div class=\"toc-list\">{}<div class=\"bottom-navi\">{MIDDLE}</div>\n</div>\n</>",
        b.abbr,
        toc_icon(b),
        tree.list(&top)
    )?;
    for (pos, page) in pages.iter().enumerate() {
        write!(out, "{}\n{sheet}", page.key)?;
        let (rep, mark) = &marks[pos];
        make_image(out, *rep, pos, false, mark)?;
    }
    for (i, row) in rows[..count].iter().enumerate() {
        if row.chapter && row.level > usize::from(b.multi) {
            redirect(out, &row.title, &tree.keys[i])?
        }
    }
    rows.truncate(count);
    Ok(())
}

pub(super) fn generate(
    b: &Book,
    scratch: &Path,
    out: &mut impl Write,
) -> AppResult<(PathBuf, usize)> {
    let image = matches!(b.kind, 'A' | 'B');
    let mut rows = if matches!(b.kind, 'B' | 'D') {
        b.contents()?
    } else {
        vec![]
    };
    let entries = if b.kind == 'A' || (b.kind == 'B' && b.options.add_extra_index) {
        b.read_set("index", Kind::Index)?
    } else {
        vec![]
    };
    let data = if image {
        scratch.join("imgs")
    } else {
        b.base.join("data")
    };
    let (pages, lengths) = if image {
        prepare_pages(b, &data, if b.kind == 'A' { &entries } else { &rows })?
    } else {
        (vec![], vec![])
    };
    let mut words = vec![];
    let mut chapters = BTreeMap::new();
    let mut volumes = b.starts.len();
    match b.kind {
        'A' => simple_images(b, &pages, &lengths, &mut chapters, out)?,
        'C' => {
            for (i, row) in index::read(&b.base.join("index.txt"), Kind::Text, 1)?
                .into_iter()
                .enumerate()
            {
                writeln!(
                    out,
                    "{}\n{}<div class=\"index\" style=\"display:none;\">{:010}|{}</div>\n{}</>",
                    row.title,
                    css(b, ""),
                    i + 1,
                    row.title,
                    plain_body(b, &row)
                )?;
                words.push(row.title);
            }
        }
        _ => {
            if rows.is_empty() {
                return Err("缺少综合索引 index_all.txt 或 toc_all.txt".into());
            }
            if b.kind == 'D' && b.multi {
                volumes = rows.iter().map(|r| r.vol).max().unwrap().max(b.names.len())
            }
            hierarchical(b, &mut rows, &pages, &lengths, out)?;
            if b.simp {
                for row in rows {
                    if row.chapter && row.level <= usize::from(b.multi) {
                        let key = format!("{}_{}", b.abbr, row.title);
                        chapters.entry(row.title).or_insert(key);
                    } else {
                        words.push(row.title);
                    }
                }
            }
        }
    }
    if b.kind == 'A' || (b.kind == 'B' && b.options.add_extra_index) {
        if entries.is_empty() && b.kind == 'A' && b.inputs("toc")?.is_empty() {
            return Err("缺少 index.txt 或 toc.txt".into());
        }
        for row in entries {
            let page = &pages[row.physical(&b.starts, &lengths)?];
            redirect(out, &row.title, &page.key)?;
            words.push(row.title);
        }
    }
    let syns = b.base.join("syns.txt");
    if syns.is_file() {
        for row in index::read_optional(&syns, Kind::Text, 1)? {
            redirect(out, &row.title, &row.body)?;
            words.push(row.title);
        }
    }
    if b.simp {
        // A chapter's displayed title may differ from its actual MDX key.
        let originals: HashSet<_> = words.iter().map(String::as_str).collect();
        chapters.retain(|name, _| !originals.contains(name.as_str()));
        let keys: HashSet<_> = chapters.values().map(String::as_str).collect();
        let lookup = words.iter().chain(chapters.keys()).map(String::as_str);
        for (alias, target) in chinese::aliases(lookup) {
            if !keys.contains(alias.as_str()) {
                redirect(
                    out,
                    &alias,
                    chapters.get(target).map_or(target, String::as_str),
                )?
            }
        }
    }
    Ok((data, volumes))
}
