use anyhow::{ensure, Result};
use image::{
    imageops::{self, FilterType},
    ImageReader, Rgb, RgbImage,
};
use std::io::Cursor;

pub fn decode(bytes: &[u8]) -> Result<RgbImage> {
    ensure!(
        !bytes.is_empty() && bytes.len() <= 64 * 1024 * 1024,
        "Az OCR képfájlja legfeljebb 64 MiB méretű lehet."
    );
    let (w, h) = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w as u64 * h as u64 <= 40000000,
        "Az OCR képe legfeljebb 40 millió képpontot tartalmazhat."
    );
    let mut image = image::load_from_memory(bytes)?;
    if image.color().has_alpha() {
        let mut white = RgbImage::from_pixel(w, h, Rgb([255; 3]));
        for (src, dst) in image.to_rgba8().pixels().zip(white.pixels_mut()) {
            let alpha = src[3] as u32;
            for k in 0..3 {
                dst[k] = ((src[k] as u32 * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
            }
        }
        image = image::DynamicImage::ImageRgb8(white);
    }
    if w.max(h) > 1700 {
        image = image.resize(1700, 1700, FilterType::Lanczos3);
    }
    Ok(image.into_rgb8())
}
pub(super) fn luma(p: &Rgb<u8>) -> u8 {
    ((299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32 + 500) / 1000) as u8
}
fn adjust(mut image: RgbImage, contrast: f32, sharp: Option<(f32, f32)>) -> RgbImage {
    if let Some((sigma, weight)) = sharp {
        let blur = imageops::blur(&image, sigma);
        for (p, smooth) in image.pixels_mut().zip(blur.pixels()) {
            for k in 0..3 {
                let diff = p[k] as f32 - smooth[k] as f32;
                if diff.abs() > 2. {
                    p[k] = (p[k] as f32 + diff * weight).round().clamp(0., 255.) as u8;
                }
            }
        }
    }
    let mean = (image.pixels().map(|p| luma(p) as u64).sum::<u64>() as f64
        / (image.width() * image.height()) as f64)
        .round() as f32;
    for v in image.as_mut() {
        *v = (mean + (*v as f32 - mean) * contrast).clamp(0., 255.) as u8;
    }
    image
}
fn gray(image: &RgbImage) -> RgbImage {
    let (w, h) = image.dimensions();
    let data = image.pixels().map(luma).collect::<Vec<_>>();
    let mut min = 255;
    let mut max = 0;
    let mut out = RgbImage::from_fn(w, h, |x, y| {
        let mut window = [0; 9];
        for i in 0..3 {
            for j in 0..3 {
                let row = (y + i).saturating_sub(1).min(h - 1);
                let col = (x + j).saturating_sub(1).min(w - 1);
                window[(i * 3 + j) as usize] = data[(row * w + col) as usize];
            }
        }
        window.sort_unstable();
        let m = window[4];
        min = min.min(m);
        max = max.max(m);
        Rgb([m; 3])
    });
    if min < max {
        for v in out.as_mut() {
            *v = (((*v - min) as u32 * 255) / (max - min) as u32) as u8;
        }
    }
    out
}
pub const ORDER: [&str; 10] = [
    "eredeti",
    "alap_kontrasztos",
    "szurke_alap",
    "nagyitott_elesitett",
    "kuszobolt_160",
    "nagyitott",
    "szurke",
    "szurke_elesitett",
    "szurke_invertalt",
    "invertalt_kuszobolt_160",
];
pub struct Variants {
    base: RgbImage,
    large: Option<RgbImage>,
    gray: Option<RgbImage>,
    sharp: Option<RgbImage>,
}
impl Variants {
    pub fn original(&self) -> &RgbImage {
        &self.base
    }
    pub fn new(base: RgbImage) -> Self {
        Self {
            base,
            large: None,
            gray: None,
            sharp: None,
        }
    }
    pub fn get(&mut self, idx: usize) -> RgbImage {
        match idx {
            0 => return self.base.clone(),
            1 => return adjust(self.base.clone(), 1.18, Some((1.1, 1.6))),
            2 => return gray(&self.base),
            _ => {}
        }
        let large = self.large.get_or_insert_with(|| {
            let (w, h) = self.base.dimensions();
            let factor = if w.max(h) <= 1400 { 3 } else { 2 };
            imageops::resize(&self.base, w * factor, h * factor, FilterType::Lanczos3)
        });
        if idx == 3 {
            return adjust(large.clone(), 1.38, Some((1.4, 2.1)));
        }
        if idx == 5 {
            return adjust(large.clone(), 1.12, None);
        }
        let gray = self.gray.get_or_insert_with(|| gray(large));
        if idx == 6 {
            return adjust(gray.clone(), 1.55, None);
        }
        let mut img = self
            .sharp
            .get_or_insert_with(|| adjust(gray.clone(), 1.95, Some((1.2, 1.8))))
            .clone();
        if idx >= 8 {
            imageops::invert(&mut img);
        }
        if idx == 4 || idx == 9 {
            for v in img.as_mut() {
                *v = if *v >= 160 { 255 } else { 0 };
            }
        }
        img
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn alpha_is_composited_over_white() {
        use super::*;
        let rgba =
            image::RgbaImage::from_raw(3, 1, vec![0, 0, 0, 255, 0, 0, 0, 0, 255, 0, 127, 128])
                .unwrap();
        let mut output = Cursor::new(Vec::new());
        rgba.write_to(&mut output, image::ImageFormat::Png).unwrap();
        let img = decode(output.get_ref()).unwrap();
        assert_eq!(img.as_raw(), &[0, 0, 0, 255, 255, 255, 255, 127, 191]);
    }
    #[test]
    fn image_size_limits_precede_pixel_allocation() {
        use super::*;
        let mut output = Cursor::new(Vec::new());
        RgbImage::new(1, 1)
            .write_to(&mut output, image::ImageFormat::Png)
            .unwrap();
        let mut png = output.into_inner();
        // Érvényes, 10000 × 10000-es IHDR blokk, a képadat továbbra is egy képpont.
        png[16..33].copy_from_slice(&[0, 0, 39, 16, 0, 0, 39, 16, 8, 2, 0, 0, 0, 53, 44, 245, 112]);
        assert!(decode(&png).unwrap_err().to_string().contains("40 millió"));
        assert!(decode(&vec![0; 64 * 1024 * 1024 + 1])
            .unwrap_err()
            .to_string()
            .contains("64 MiB"));
    }
    #[test]
    fn variants_preserve_shapes() {
        use super::*;
        let img = RgbImage::from_fn(12, 10, |x, y| Rgb([(x * y) as u8, 1, 55]));
        let mut variants = Variants::new(img);
        for i in 0..10 {
            let v = variants.get(i);
            assert_eq!(v.dimensions(), if i < 3 { (12, 10) } else { (36, 30) });
            if i == 4 || i == 9 {
                assert!(v.as_raw().iter().all(|n| *n == 255 || *n == 0));
            }
        }
        assert!(decode(b"").is_err());
        assert!(decode(b"bad").is_err());
    }
}
