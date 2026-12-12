use super::*;
use hayro::hayro_interpret::{
    BlendMode, CacheKey, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageData,
    ImageDrawProps, InterpreterCache, SoftMask,
    font::GlyphRun,
    interpret_page,
    kurbo::{Affine, BezPath, Rect},
};
use image::{DynamicImage, GrayImage, RgbImage};

struct Extractor<'a> {
    dest: &'a Path,
    seen: HashSet<u128>,
    page: usize,
    index: usize,
    error: Option<String>,
}
impl Extractor<'_> {
    fn save(&mut self, image: Image<'_, '_>) -> AppResult<()> {
        self.index += 1;
        if !self.seen.insert(image.cache_key()) {
            return Ok(());
        }
        let target = self
            .dest
            .join(format!("{:06}_{:03}", self.page, self.index));
        let mut decoded = None;
        match image {
            Image::Stencil(s) => s.with_stencil(
                |mask, _| {
                    decoded = GrayImage::from_raw(mask.width, mask.height, mask.data)
                        .map(DynamicImage::ImageLuma8);
                },
                None,
            ),
            Image::Raster(r) => {
                let data = r.stream().raw_data();
                if data.starts_with(&[0xff, 0xd8, 0xff]) || data.starts_with(b"\0\0\0\x0cjP  ") {
                    fs::write(
                        target.with_extension(if data[0] == 255 { "jpg" } else { "jp2" }),
                        data,
                    )?;
                    return Ok(());
                }
                r.with_rgba(
                    |pixels, alpha| {
                        decoded = match pixels {
                            ImageData::Rgb(rgb) => {
                                RgbImage::from_raw(rgb.width, rgb.height, rgb.data)
                                    .map(DynamicImage::ImageRgb8)
                            }
                            ImageData::Luma(gray) => {
                                GrayImage::from_raw(gray.width, gray.height, gray.data)
                                    .map(DynamicImage::ImageLuma8)
                            }
                        };
                        if let (Some(mask), Some(img)) = (alpha, decoded.as_ref()) {
                            let mut rgba = img.to_rgba8();
                            if let Some(gray) =
                                GrayImage::from_raw(mask.width, mask.height, mask.data)
                            {
                                let alpha = image::imageops::resize(
                                    &gray,
                                    img.width(),
                                    img.height(),
                                    image::imageops::FilterType::Triangle,
                                );
                                for (pixel, a) in rgba.pixels_mut().zip(alpha.pixels()) {
                                    pixel[3] = a[0]
                                }
                                decoded = Some(DynamicImage::ImageRgba8(rgba));
                            }
                        }
                    },
                    None,
                );
            }
        }
        decoded
            .ok_or("无法解码嵌入图片")?
            .save(target.with_extension("png"))?;
        Ok(())
    }
}
impl Device<'_> for Extractor<'_> {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'_>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(
        &mut self,
        _: f32,
        _: Option<SoftMask<'_>>,
        _: BlendMode,
        _: bool,
        _: bool,
    ) {
    }
    fn draw_glyph_run(&mut self, _: &GlyphRun<'_, '_>, _: DrawProps<'_>, _: &DrawMode) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}
    fn draw_image(&mut self, image: Image<'_, '_>, _: ImageDrawProps<'_>) {
        if self.error.is_none()
            && let Err(e) = self.save(image)
        {
            self.error = Some(format!("第 {} 页图片 {}：{e}", self.page, self.index))
        }
    }
}
pub fn extract(path: &Path, dest: &Path) -> AppResult<()> {
    fs::create_dir(dest)?;
    let pdf = Pdf::new(fs::read(path)?).map_err(|e| format!("无法读取 PDF：{e:?}"))?;
    let cache = InterpreterCache::new();
    let mut device = Extractor {
        dest,
        seen: HashSet::new(),
        page: 0,
        index: 0,
        error: None,
    };
    for (i, page) in pdf.pages().iter().enumerate() {
        device.page = i + 1;
        device.index = 0;
        let mut ctx = Context::new(
            Affine::IDENTITY,
            Rect::new(0., 0., 1., 1.),
            &cache,
            pdf.xref(),
            InterpreterSettings::default(),
        );
        interpret_page(page, &mut ctx, &mut device);
        if let Some(error) = device.error {
            return Err(error.into());
        }
    }
    if device.seen.is_empty() {
        return Err("没有可提取的嵌入图片，请用菜单 42 渲染整页".into());
    }
    println!("提取 {} 张独立图片", device.seen.len());
    Ok(())
}
