mod extract;
use crate::{
    AppResult, amb,
    index::{self, Kind, Row},
    native::stage,
};
pub use extract::extract;
use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{InterpreterSettings, font::FontQuery, hayro_cmap::CidFamily},
    hayro_syntax::Pdf,
    vello_cpu::color::palette::css::WHITE,
};
use lopdf::{Document, Object, ObjectId, Stream, dictionary};
use std::{
    collections::{HashMap, HashSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

fn load(path: &Path) -> AppResult<Document> {
    let doc = Document::load(path)?;
    if doc.is_encrypted() {
        return Err("请先解锁 PDF".into());
    }
    Ok(doc)
}

fn bookmarks(doc: &Document) -> AppResult<String> {
    let root = doc.catalog()?;
    if !root.has(b"Outlines") {
        return Ok(String::new());
    }
    let tree = root.get_deref(b"Outlines", doc)?.as_dict()?;
    if !tree.has(b"First") {
        return Ok(String::new());
    }
    let pages: HashMap<_, _> = doc.get_pages().into_iter().map(|(n, id)| (id, n)).collect();
    let mut named = Default::default();
    if let Ok(names) = root.get_deref(b"Names", doc).and_then(Object::as_dict)
        && let Ok(dests) = names.get_deref(b"Dests", doc).and_then(Object::as_dict)
    {
        doc.get_named_destinations(dests, &mut named)?;
    }
    let mut stack = vec![(tree.get(b"First")?.as_reference()?, 0)];
    let mut seen = HashSet::new();
    let mut result = String::new();
    while let Some((id, level)) = stack.pop() {
        if !seen.insert(id) || level > 512 {
            return Err("PDF 书签循环或层级过深".into());
        }
        let item = doc.get_dictionary(id)?;
        let title = lopdf::decode_text_string(item.get_deref(b"Title", doc)?)?
            .replace(['\n', '\r', '\t'], " ");
        let dest = item
            .get_deref(b"Dest", doc)
            .or_else(|_| item.get_deref(b"A", doc)?.as_dict()?.get_deref(b"D", doc))
            .ok();
        let page = match dest {
            Some(Object::Array(arr)) => arr.first(),
            Some(Object::Name(key) | Object::String(key, _)) => {
                named.get(key).and_then(|v| v.page().ok()).or_else(|| {
                    let value = root
                        .get_deref(b"Dests", doc)
                        .ok()?
                        .as_dict()
                        .ok()?
                        .get_deref(key, doc)
                        .ok()?;
                    value.as_array().ok()?.first()
                })
            }
            _ => None,
        };
        write!(result, "{}{}", "\t".repeat(level), title.trim())?;
        if let Some(n) = page
            .and_then(|o| o.as_reference().ok())
            .and_then(|id| pages.get(&id))
        {
            write!(result, "\t{n}")?
        }
        result.push('\n');
        for (key, depth) in [
            (b"Next".as_slice(), level),
            (b"First".as_slice(), level + 1),
        ] {
            if let Ok(child) = item.get(key).and_then(Object::as_reference) {
                stack.push((child, depth))
            }
        }
    }
    Ok(result)
}
pub fn outline(path: &Path) -> AppResult<String> {
    let toc = bookmarks(&load(path)?)?;
    if toc.is_empty() {
        return Err("PDF 没有书签".into());
    }
    Ok(toc)
}

fn set_outline(
    doc: &mut Document,
    rows: &[Row],
    starts: &[usize],
    lengths: &[usize],
) -> AppResult<()> {
    let pages = doc.get_pages().into_values().collect::<Vec<_>>();
    let root = doc.add_object(dictionary! {"Type"=>"Outlines"});
    let mut ancestors = vec![root];
    let mut last: HashMap<ObjectId, ObjectId> = HashMap::new();
    let mut counts: HashMap<ObjectId, i64> = HashMap::new();
    for row in rows {
        ancestors.truncate(row.level + 1);
        let parent = *ancestors.get(row.level).ok_or("书签层级跳跃")?;
        let mut item = dictionary! {"Parent"=>parent,"Title"=>lopdf::text_string(&row.title)};
        if row.vol > starts.len() {
            return Err(format!("{}：书签卷号无效", row.title).into());
        }
        if row.page != 0 {
            let page = pages[row.physical(starts, lengths)?];
            item.set(
                "Dest",
                vec![Object::Reference(page), Object::Name(b"Fit".to_vec())],
            );
        }
        let id = doc.add_object(item);
        if let Some(prev) = last.insert(parent, id) {
            doc.get_dictionary_mut(prev)?.set("Next", id);
            doc.get_dictionary_mut(id)?.set("Prev", prev);
        } else {
            doc.get_dictionary_mut(parent)?.set("First", id)
        }
        for &p in &ancestors {
            *counts.entry(p).or_default() += 1
        }
        ancestors.push(id);
    }
    for (parent, id) in last {
        let item = doc.get_dictionary_mut(parent)?;
        item.set("Last", id);
        item.set("Count", counts[&parent]);
    }
    doc.catalog_mut()?.set("Outlines", root);
    Ok(())
}
pub fn import(path: &Path, toc: &Path, dest: &Path) -> AppResult<()> {
    let mut doc = load(path)?;
    let len = doc.get_pages().len();
    set_outline(&mut doc, &index::read(toc, Kind::Toc, 1)?, &[1], &[len])?;
    doc.save(dest)?;
    Ok(())
}

fn settings() -> InterpreterSettings {
    let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into()))
        .join("Fonts");
    let cjk = OnceLock::new();
    InterpreterSettings {
        font_resolver: Arc::new(move |query| match query {
            FontQuery::Standard(s) => Some(s.get_font_data()),
            FontQuery::Fallback(f) => {
                if f.character_collection.as_ref().is_some_and(|cc| {
                    matches!(
                        cc.family,
                        CidFamily::AdobeGB1
                            | CidFamily::AdobeCNS1
                            | CidFamily::AdobeJapan1
                            | CidFamily::AdobeKorea1
                    )
                }) {
                    let data = cjk.get_or_init(|| {
                        ["msyh.ttc", "msjh.ttc", "simsun.ttc", "msgothic.ttc"]
                            .iter()
                            .find_map(|name| fs::read(fonts.join(name)).ok().map(Arc::new))
                    });
                    if let Some(bytes) = data {
                        return Some((bytes.clone(), 0));
                    }
                }
                Some(f.pick_standard_font().get_font_data())
            }
        }),
        ..Default::default()
    }
}
pub fn render(path: &Path, dest: &Path, dpi: u32, material: bool) -> AppResult<()> {
    fs::create_dir(dest)?;
    let folder = if material {
        let toc = bookmarks(&load(path)?)?;
        amb::prepare(
            dest,
            &path.file_stem().unwrap().to_string_lossy(),
            "PDF",
            1,
            &toc,
        )?;
        let imgs = dest.join("imgs");
        fs::create_dir(&imgs)?;
        imgs
    } else {
        dest.to_owned()
    };
    let pdf = Pdf::new(fs::read(path)?).map_err(|e| format!("无法读取 PDF：{e:?}"))?;
    if pdf.pages().is_empty() {
        return Err("PDF 没有页面".into());
    }
    let scale = dpi as f32 / 72.0;
    let opts = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };
    let interpreter = settings();
    let cache = RenderCache::new();
    let render = RenderSettings::default();
    for (i, page) in pdf.pages().iter().enumerate() {
        let (w, h) = page.render_dimensions();
        let (w, h) = ((w * scale).ceil(), (h * scale).ceil());
        if !(1.0..=65535.).contains(&w) || !(1.0..=65535.).contains(&h) || w * h > 120_000_000.0 {
            return Err(format!("第 {} 页尺寸异常或过大，请降低 DPI", i + 1).into());
        }
        let pixmap = hayro::render(page, &cache, &interpreter, &render, &opts);
        fs::write(folder.join(format!("{:06}.png", i + 1)), pixmap.into_png()?)?;
    }
    Ok(())
}

fn image_stream(path: &Path) -> AppResult<(Stream, u32, u32)> {
    let bytes = fs::read(path)?;
    let mut dict = dictionary! {"Type"=>"XObject","Subtype"=>"Image"};
    let (w, h, data) = if bytes.starts_with(b"\0\0\0\x0cjP  ") {
        let img = hayro_jpeg2000::Image::new(&bytes, &Default::default())
            .map_err(|e| format!("JPEG 2000: {e:?}"))?;
        dict.set("Filter", "JPXDecode");
        (img.width(), img.height(), bytes)
    } else {
        let format = image::guess_format(&bytes)?;
        let img = image::load_from_memory_with_format(&bytes, format)?;
        dict.set("BitsPerComponent", 8);
        dict.set(
            "ColorSpace",
            if img.color().has_color() {
                "DeviceRGB"
            } else {
                "DeviceGray"
            },
        );
        let (w, h) = (img.width(), img.height());
        // PDF's color space must match the encoded components, not the RGB decoder output.
        let keep_jpeg = if format == image::ImageFormat::Jpeg {
            let mut jpeg =
                zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(&bytes));
            jpeg.decode_headers().map_err(|e| format!("JPEG: {e:?}"))?;
            jpeg.input_colorspace()
                .is_some_and(|cs| matches!(cs.num_components(), 1 | 3))
        } else {
            false
        };
        let data = if keep_jpeg {
            dict.set("Filter", "DCTDecode");
            bytes
        } else {
            dict.set("Filter", "FlateDecode");
            let pixels = if img.color().has_alpha() {
                dict.set("ColorSpace", "DeviceRGB");
                img.into_rgba8()
                    .pixels()
                    .flat_map(|p| {
                        let a = u32::from(p[3]);
                        [p[0], p[1], p[2]]
                            .map(|x| ((u32::from(x) * a + 255 * (255 - a) + 127) / 255) as u8)
                    })
                    .collect()
            } else if img.color().has_color() {
                img.into_rgb8().into_raw()
            } else {
                img.into_luma8().into_raw()
            };
            miniz_oxide::deflate::compress_to_vec_zlib(&pixels, 6)
        };
        (w, h, data)
    };
    dict.set("Width", w);
    dict.set("Height", h);
    Ok((Stream::new(dict, data), w, h))
}

pub fn compose(source: &Path, output: Option<PathBuf>, material: bool) -> AppResult<()> {
    let (name, groups, starts, rows) = if material {
        let book = amb::Book::load(source)?;
        let groups = book.images()?;
        let rows = book.contents()?;
        (book.name, groups, book.starts, rows)
    } else {
        let toc = ["toc.txt", "toc_all.txt"]
            .into_iter()
            .map(|n| source.join(n))
            .find(|p| p.is_file());
        let rows = if let Some(path) = toc {
            index::read(&path, Kind::Toc, 1)?
        } else {
            vec![]
        };
        (
            source.file_name().unwrap().to_string_lossy().into_owned(),
            vec![amb::images(source, false)?],
            vec![1],
            rows,
        )
    };
    let target = output.unwrap_or_else(|| source.with_file_name(format!("{name}.pdf")));
    stage(&target, |dest| {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let mut kids = vec![];
        let lengths = groups.iter().map(Vec::len).collect::<Vec<_>>();
        for path in groups.iter().flatten() {
            let (stream, w, h) =
                image_stream(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let image = doc.add_object(stream);
            let (w, h) = (w as f32 * 0.75, h as f32 * 0.75);
            let content = doc.add_object(Stream::new(
                dictionary! {},
                format!("q {w} 0 0 {h} 0 0 cm /Im Do Q").into_bytes(),
            ));
            let page=doc.add_object(dictionary!{
                "Type"=>"Page","Parent"=>pages,"MediaBox"=>vec![0.into(),0.into(),w.into(),h.into()],
                "Resources"=>dictionary!{"XObject"=>dictionary!{"Im"=>image}},"Contents"=>content
            });
            kids.push(Object::Reference(page));
        }
        doc.objects.insert(
            pages,
            dictionary! {"Type"=>"Pages","Count"=>kids.len() as i64,"Kids"=>kids}.into(),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        if !rows.is_empty() {
            set_outline(&mut doc, &rows, &starts, &lengths)?
        }
        doc.save(dest)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_page_preserves_duplicate_bookmarks_and_unlinked_parent() -> AppResult<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path();
        image::GrayImage::new(48, 24).save(dir.join("1.png"))?;
        let toc = "上篇\n\t同名\t1\n下篇\t1\n\t同名\t1\n";
        fs::write(dir.join("toc.txt"), toc)?;
        let pdf = dir.join("image.pdf");
        compose(dir, Some(pdf.clone()), false)?;
        assert_eq!(outline(&pdf)?, toc);
        let rendered = dir.join("pages");
        render(&pdf, &rendered, 96, false)?;
        assert_eq!(
            image::image_dimensions(rendered.join("000001.png"))?,
            (48, 24)
        );
        fs::write(dir.join("toc.txt"), "越界\t2\n")?;
        let invalid = dir.join("invalid.pdf");
        assert!(compose(dir, Some(invalid.clone()), false).is_err());
        assert!(!invalid.exists());
        Ok(())
    }
}
