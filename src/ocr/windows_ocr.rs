use anyhow::Result;
use image::RgbImage;
use windows::{
    core::HSTRING,
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
};

pub struct Recognizers {
    pub engines: Vec<(&'static str, OcrEngine)>,
    initialized: bool,
}
impl Recognizers {
    pub fn new() -> Self {
        let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
        let mut engines = vec![];
        if initialized {
            if let Ok(available) = OcrEngine::AvailableRecognizerLanguages() {
                let tags: Vec<_> = available
                    .into_iter()
                    .filter_map(|l| l.LanguageTag().ok())
                    .map(|s| s.to_string().to_lowercase())
                    .collect();
                for (tag, short) in [("hu-HU", "hu"), ("en-US", "en")] {
                    if !tags.iter().any(|t| t == short || t == &tag.to_lowercase()) {
                        continue;
                    }
                    if let Ok(e) = Language::CreateLanguage(&HSTRING::from(tag))
                        .and_then(|l| OcrEngine::TryCreateFromLanguage(&l))
                    {
                        engines.push((tag, e));
                    }
                }
            }
        }
        Self {
            engines,
            initialized,
        }
    }
    pub fn read(&self, image: &RgbImage) -> Result<Vec<(&'static str, String)>> {
        if self.engines.is_empty() {
            return Ok(vec![]);
        }
        let mut bytes = Vec::with_capacity(image.as_raw().len() / 3 * 4);
        for p in image.pixels() {
            bytes.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bytes)?;
        let buffer = writer.DetachBuffer()?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &buffer,
            BitmapPixelFormat::Bgra8,
            image.width() as i32,
            image.height() as i32,
            BitmapAlphaMode::Ignore,
        )?;
        let mut out = vec![];
        for (tag, engine) in &self.engines {
            let Ok(result) = engine.RecognizeAsync(&bitmap).and_then(|a| a.join()) else {
                continue;
            };
            let lines = result
                .Lines()?
                .into_iter()
                .filter_map(|line| line.Text().ok())
                .map(|s| s.to_string().trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>();
            let text = if lines.is_empty() {
                result.Text()?.to_string()
            } else {
                lines.join("\n")
            };
            if !text.trim().is_empty() {
                out.push((*tag, text));
            }
        }
        Ok(out)
    }
}
impl Drop for Recognizers {
    fn drop(&mut self) {
        self.engines.clear();
        if self.initialized {
            unsafe {
                RoUninitialize();
            }
        }
    }
}
