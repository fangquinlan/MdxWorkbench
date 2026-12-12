use crate::{AppResult, amb, native::text};
use md5::{Digest, Md5};
use std::{fs, path::Path};

fn words(data: &[u8]) -> [u32; 4] {
    std::array::from_fn(|i| u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().unwrap()))
}
fn decrypt(data: &mut [u8], key: &[u8]) {
    let [a, b, c, d] = words(&Md5::digest(key));
    let mix = |value: u32, left: u32, right: u32, sum: u32| {
        (value << 4).wrapping_add(left) ^ sum.wrapping_add(value) ^ (value >> 5).wrapping_add(right)
    };
    for block in data.chunks_exact_mut(16) {
        let mut v = words(block);
        let mut sum = 0xe3779b90u32;
        for _ in 0..16 {
            v[3] = v[3].wrapping_sub(mix(v[0], c, b, sum));
            v[2] = v[2].wrapping_sub(mix(v[3], a, d, sum));
            v[1] = v[1].wrapping_sub(mix(v[2], c, d, sum));
            v[0] = v[0].wrapping_sub(mix(v[1], a, b, sum));
            sum = sum.wrapping_add(0x61c88647);
        }
        for (chunk, n) in block.chunks_exact_mut(4).zip(v) {
            chunk.copy_from_slice(&n.to_le_bytes())
        }
    }
}
fn decode(mut bytes: Vec<u8>, target: &Path) -> AppResult<()> {
    if !bytes.starts_with(b"HH") {
        if bytes.starts_with(b"\0\0\0\x0cjP  ") {
            hayro_jpeg2000::Image::new(&bytes, &Default::default())
                .map_err(|e| format!("{e:?}"))?;
            fs::write(target.with_extension("jp2"), bytes)?;
        } else {
            let fmt = image::guess_format(&bytes)?;
            image::load_from_memory_with_format(&bytes, fmt)?;
            fs::write(target.with_extension(fmt.extensions_str()[0]), bytes)?;
        }
        return Ok(());
    }
    let header = bytes.get(..32).ok_or("PDG 头部不完整")?;
    let kind = header[15];
    if !matches!(kind, 0 | 2) {
        return Err(format!("不支持 PDG {kind:02X}H 变体").into());
    }
    let w = u16::from_le_bytes([header[16], header[17]]);
    let h = u16::from_le_bytes([header[18], header[19]]);
    let offset = u32::from_le_bytes(header[24..28].try_into()?) as usize;
    let size = u32::from_le_bytes(header[28..32].try_into()?) as usize;
    let pixels = w as usize * h as usize;
    if pixels == 0
        || pixels > 120_000_000
        || size == 0
        || offset < 32
        || offset + size > bytes.len()
    {
        return Err("PDG 尺寸或数据范围无效".into());
    }
    let (header, body) = bytes.split_at_mut(offset);
    let data = &mut body[..size];
    if kind == 2 {
        decrypt(data, header.get(0x40..0x70).ok_or("缺少 02H 密钥材料")?)
    }
    let mut gray = Vec::with_capacity(pixels);
    let mut decoder = fax::decoder::Group4Decoder::new(
        data.iter().copied().map(Ok::<_, std::convert::Infallible>),
        w,
    )?;
    for y in 1..=h {
        match decoder.advance() {
            Ok(fax::decoder::DecodeStatus::Incomplete) => {}
            _ => return Err(format!("CCITT 第 {y} 行解码失败").into()),
        }
        gray.extend(
            decoder
                .line()
                .pels()
                .map(|c| if c == fax::Color::White { 255 } else { 0 }),
        );
    }
    image::GrayImage::from_raw(w.into(), h.into(), gray)
        .ok_or("位图不完整")?
        .save(target.with_extension("png"))?;
    Ok(())
}

fn metadata(path: &Path) -> AppResult<String> {
    let data = fs::read(path)?;
    if data.starts_with(&[255, 254]) || data.starts_with(&[254, 255]) || !data.contains(&0) {
        return text(path);
    }
    if !data.len().is_multiple_of(2) {
        return Err("UTF-16 元数据不完整".into());
    }
    Ok(String::from_utf16(
        &data
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect::<Vec<_>>(),
    )?)
}
pub fn prepare(source: &Path, dest: &Path) -> AppResult<()> {
    let files = amb::images(source, true)?;
    let imgs = dest.join("imgs");
    fs::create_dir_all(&imgs)?;
    let itf = source.join("FreePic2Pdf.itf");
    let info = if itf.exists() {
        metadata(&itf)?
    } else {
        String::new()
    };
    let field = |name: &str| {
        info.lines()
            .find_map(|s| s.trim().strip_prefix(name))
            .filter(|s| !s.is_empty())
    };
    let fallback = source.file_name().unwrap().to_string_lossy();
    let title = field("Title=").unwrap_or(&fallback);
    let start = field("TextPage=")
        .or_else(|| field("BasePage="))
        .map(str::parse)
        .transpose()?
        .unwrap_or(1);
    if !(1..=files.len()).contains(&start) {
        return Err("正文起始页超出 PDG 页数".into());
    }
    let toc = source.join("FreePic2Pdf_bkmk.txt");
    let outline = if toc.exists() {
        metadata(&toc)?
    } else {
        String::new()
    };
    amb::prepare(dest, title, "PDG", start, &outline)?;
    for (i, path) in files.iter().enumerate() {
        decode(fs::read(path)?, &imgs.join(format!("{:06}", i + 1)))
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}
