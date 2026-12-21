//! A RapidOCR három PP-OCR modellje közvetlenül az ONNX Runtime-on fut.
//! Az előfeldolgozás RGB-ből BGR sorrendű NCHW tenzort készít.
use super::models;
use anyhow::{ensure, Context, Result};
use image::{
    imageops::{self, FilterType},
    RgbImage,
};
use ort::{session::Session, value::Tensor};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Rapid {
    det: Session,
    cls: Session,
    rec: Session,
    alphabet: Vec<String>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: u32,
    y: u32,
    right: u32,
    bottom: u32,
}
impl Rect {
    fn width(self) -> u32 {
        self.right - self.x
    }
    fn height(self) -> u32 {
        self.bottom - self.y
    }
    fn center(self) -> f32 {
        (self.y + self.bottom) as f32 * 0.5
    }
    fn union(self, b: Self) -> Self {
        Self {
            x: self.x.min(b.x),
            y: self.y.min(b.y),
            right: self.right.max(b.right),
            bottom: self.bottom.max(b.bottom),
        }
    }
    fn overlap(self, b: Self) -> bool {
        let min_h = self.height().min(b.height()) as f32;
        let v = self.bottom.min(b.bottom).saturating_sub(self.y.max(b.y));
        let h = self.right.min(b.right).saturating_sub(self.x.max(b.x));
        min_h > 0. && v as f32 >= min_h * 0.7 && h as f32 > 2f32.max(min_h * 0.05)
    }
    fn crop(self, img: &RgbImage) -> RgbImage {
        imageops::crop_imm(img, self.x, self.y, self.width(), self.height()).to_image()
    }
}
#[derive(Clone, Debug)]
struct Reading {
    rect: Rect,
    text: String,
    confidence: f32,
}

fn session(data: &[u8]) -> Result<Session> {
    let mut builder = Session::builder()?
        .with_intra_threads(1)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .with_inter_threads(1)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .with_parallel_execution(false)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(builder.commit_from_memory(data)?)
}
fn run(
    session: &mut Session,
    img: &RgbImage,
    width: u32,
    height: u32,
    content: u32,
) -> Result<(Vec<usize>, Vec<f32>)> {
    let resized = imageops::resize(img, content, height, FilterType::Triangle);
    let stride = width as usize * height as usize;
    let mut input = vec![0f32; 3 * stride];
    for (x, y, p) in resized.enumerate_pixels() {
        let i = (y * width + x) as usize;
        for c in 0..3 {
            input[c * stride + i] = p[2 - c] as f32 / 127.5 - 1.;
        }
    }
    let tensor = Tensor::from_array(([1usize, 3, height as usize, width as usize], input))?;
    let outputs = session.run(ort::inputs![tensor])?;
    let (shape, values) = outputs[0].try_extract_tensor::<f32>()?;
    Ok((shape.iter().map(|n| *n as usize).collect(), values.to_vec()))
}
fn decode(data: &[f32], alphabet: &[String]) -> (String, f32) {
    let mut result = String::new();
    let mut prev = 0;
    let mut sum = 0.;
    let mut count = 0;
    for row in data.chunks_exact(alphabet.len()) {
        let (i, &prob) = row
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .unwrap();
        if i != 0 && i != prev {
            result.push_str(&alphabet[i]);
            sum += prob;
            count += 1;
        }
        prev = i;
    }
    (result.trim().to_owned(), sum / count.max(1) as f32)
}
/// A küszöbölt, 2 × 2 képponttal tágított maszk összefüggő szövegrészei.
/// A bemenet és az eredeti kép között a függőleges szegélyt is visszaszámítjuk.
fn regions(probs: &[f32], w: usize, h: usize, original: (u32, u32), pad: u32) -> Vec<Rect> {
    let mut mask = vec![0u8; w * h];
    for (i, p) in probs.iter().enumerate() {
        if *p < 0.3 {
            continue;
        }
        mask[i] = 1;
        if i % w + 1 < w {
            mask[i + 1] = 1;
        }
        if i + w < mask.len() {
            mask[i + w] = 1;
            if i % w + 1 < w {
                mask[i + w + 1] = 1;
            }
        }
    }
    let mut todo = vec![];
    let mut boxes = vec![];
    let sx = original.0 as f32 / w as f32;
    let sy = (original.1 + 2 * pad) as f32 / h as f32;
    for i in 0..mask.len() {
        if mask[i] == 0 {
            continue;
        }
        todo.push(i);
        mask[i] = 0;
        let (mut l, mut r, mut t, mut b) = (w, 0, h, 0);
        let mut sum = 0.;
        let mut area = 0;
        while let Some(k) = todo.pop() {
            let (x, y) = (k % w, k / w);
            l = l.min(x);
            r = r.max(x);
            t = t.min(y);
            b = b.max(y);
            sum += probs[k];
            area += 1;
            for dy in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for dx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let j = dy * w + dx;
                    if mask[j] != 0 {
                        mask[j] = 0;
                        todo.push(j);
                    }
                }
            }
        }
        if r - l < 3 || b - t < 3 || sum / (area as f32) < 0.5 {
            continue;
        }
        let (width, height) = ((r - l) as f32, (b - t) as f32);
        let extra = 1.6 * width * height / (2. * (width + height));
        let rect = Rect {
            x: ((l as f32 - extra) * sx).round() as u32,
            y: ((t as f32 - extra) * sy - pad as f32).round() as u32,
            right: (((r as f32 + extra) * sx).round() as u32).min(original.0),
            bottom: (((b as f32 + extra) * sy - pad as f32).round() as u32).min(original.1),
        };
        if rect.right > rect.x + 3 && rect.bottom > rect.y + 3 {
            boxes.push(rect);
        }
        if boxes.len() == 1000 {
            break;
        }
    }
    boxes.sort_by_key(|r| (r.y, r.x));
    boxes
}
impl Rapid {
    pub fn new(
        dir: &Path,
        online: bool,
        stop: &AtomicBool,
        progress: &models::Progress<'_>,
    ) -> Result<Self> {
        let start = |i| {
            let bytes = models::read_cancellable(dir, i, online, stop, progress)?;
            ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
            session(&bytes)
        };
        let det = start(0)?;
        let cls = start(1)?;
        let rec = start(2)?;
        let chars = rec
            .metadata()?
            .custom("character")
            .context("Hiányzik az OCR-modell karakterkészlete.")?;
        let mut alphabet = vec![String::new()];
        alphabet.extend(chars.lines().map(str::to_owned));
        alphabet.push(" ".into());
        ensure!(alphabet.len() == 504, "Eltérő OCR-karakterkészlet.");
        Ok(Self {
            det,
            cls,
            rec,
            alphabet,
        })
    }
    fn detect(&mut self, img: &RgbImage) -> Result<Vec<Rect>> {
        let (w, h) = img.dimensions();
        let pad = if h <= 30 || w > h * 8 {
            ((w / 8).max(30) * 2).abs_diff(h) / 2
        } else {
            0
        };
        let padded = if pad > 0 {
            let mut canvas = RgbImage::new(w, h + 2 * pad);
            imageops::replace(&mut canvas, img, 0, pad.into());
            Some(canvas)
        } else {
            None
        };
        let source = padded.as_ref().unwrap_or(img);
        let h = source.height();
        let ratio = (736. / w.min(h) as f32)
            .max(1.)
            .min(4096. / w.max(h) as f32);
        let side = |n: u32| (((n as f32 * ratio).floor() / 32.).round() as u32).clamp(1, 128) * 32;
        let (x, y) = (side(w), side(h));
        let (shape, prob) = run(&mut self.det, source, x, y, x)?;
        ensure!(shape.len() == 4 && shape[2] * shape[3] == prob.len());
        Ok(regions(&prob, shape[3], shape[2], img.dimensions(), pad))
    }
    fn recognize(&mut self, img: &RgbImage, classify: bool) -> Result<(String, f32)> {
        let mut oriented = None;
        if classify && img.height() as f32 >= img.width() as f32 * 1.5 {
            oriented = Some(imageops::rotate270(img));
        }
        let input = oriented.as_ref().unwrap_or(img);
        let scaled = (48 * input.width()).div_ceil(input.height()).clamp(1, 4096);
        let mut rotated = None;
        if classify {
            let (_, scores) = run(&mut self.cls, input, 192, 48, scaled.min(192))?;
            if scores.get(1).is_some_and(|p| *p > 0.9) {
                rotated = Some(imageops::rotate180(input));
            }
        }
        let (shape, data) = run(
            &mut self.rec,
            rotated.as_ref().unwrap_or(input),
            scaled.max(320),
            48,
            scaled,
        )?;
        ensure!(shape.last() == Some(&self.alphabet.len()));
        Ok(decode(&data, &self.alphabet))
    }
    pub fn read(
        &mut self,
        img: &RgbImage,
        recover: bool,
        stop: &AtomicBool,
    ) -> Result<Option<(String, f32)>> {
        let rects = self.detect(img)?;
        let mut readings = vec![];
        for rect in rects {
            ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
            let (text, confidence) = self.recognize(&rect.crop(img), true)?;
            if !text.is_empty() && confidence >= 0.5 {
                readings.push(Reading {
                    rect,
                    text,
                    confidence,
                });
            }
        }
        if readings.is_empty() {
            return Ok(None);
        }
        if recover {
            readings = recover_groups(readings, |r| {
                if stop.load(Ordering::Relaxed) {
                    None
                } else {
                    self.recognize(&r.crop(img), false).ok()
                }
            });
        }
        let mean = readings.iter().map(|x| x.confidence).sum::<f32>() / readings.len() as f32;
        Ok(Some((merge(readings), mean)))
    }
}
fn recover_groups(
    items: Vec<Reading>,
    mut read: impl FnMut(Rect) -> Option<(String, f32)>,
) -> Vec<Reading> {
    let mut seen = vec![false; items.len()];
    let mut result = vec![];
    let mut attempts = 0;
    for (i, item) in items.iter().enumerate() {
        if seen[i] {
            continue;
        }
        let mut group = vec![i];
        seen[i] = true;
        let mut rect = item.rect;
        let mut pos = 0;
        while pos < group.len() {
            let cur = items[group[pos]].rect;
            for j in i + 1..items.len() {
                if !seen[j] && cur.overlap(items[j].rect) {
                    seen[j] = true;
                    group.push(j);
                    rect = rect.union(items[j].rect);
                }
            }
            pos += 1;
        }
        if group.len() > 1 && attempts < 8 {
            attempts += 1;
            let mean = group.iter().map(|i| items[*i].confidence).sum::<f32>() / group.len() as f32;
            if let Some((text, confidence)) =
                read(rect).filter(|(t, c)| !t.is_empty() && *c >= (mean - 0.1).max(0.75))
            {
                result.push(Reading {
                    rect,
                    text,
                    confidence,
                });
                continue;
            }
        }
        result.extend(group.into_iter().map(|i| items[i].clone()));
    }
    result
}
fn merge(mut items: Vec<Reading>) -> String {
    let mut heights = items.iter().map(|r| r.rect.height()).collect::<Vec<_>>();
    heights.sort_unstable();
    let len = items.len();
    let tolerance = 12f32.max((heights[len / 2] + heights[(len - 1) / 2]) as f32 * 0.325);
    items.sort_by(|a, b| {
        a.rect
            .center()
            .total_cmp(&b.rect.center())
            .then(a.rect.x.cmp(&b.rect.x))
    });
    let mut lines: Vec<(f32, f32, u32, Vec<Reading>)> = vec![];
    for item in items {
        let r = item.rect;
        let nearest = lines
            .iter_mut()
            .filter(|(y, h, ..)| (r.center() - y).abs() <= tolerance.max(*h * 0.65))
            .min_by(|a, b| {
                (r.center() - a.0)
                    .abs()
                    .total_cmp(&(r.center() - b.0).abs())
            });
        if let Some((y, h, top, members)) = nearest {
            let n = members.len() as f32;
            *y = (*y * n + r.center()) / (n + 1.);
            *h = (*h * n + r.height() as f32) / (n + 1.);
            *top = (*top).min(r.y);
            members.push(item);
        } else {
            lines.push((r.center(), r.height() as f32, r.y, vec![item]));
        }
    }
    lines.sort_by_key(|line| line.2);
    lines
        .into_iter()
        .map(|(_, _, _, mut members)| {
            members.sort_by_key(|m| m.rect.x);
            members
                .into_iter()
                .map(|m| m.text)
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}
#[cfg(test)]
mod tests {
    use super::*;
    fn item(x: u32, y: u32, text: &str) -> Reading {
        Reading {
            rect: Rect {
                x,
                y,
                right: x + 80,
                bottom: y + 30,
            },
            text: text.into(),
            confidence: 0.98,
        }
    }
    #[test]
    fn overlap_and_lines() {
        let v = vec![
            item(0, 0, "hello to"),
            item(60, 2, "tower"),
            item(80, 60, "go"),
            item(0, 60, "go"),
        ];
        let r = recover_groups(v.clone(), |_| Some(("hello tower".into(), 0.99)));
        assert_eq!(merge(r), "hello tower\ngo go");
        let r = recover_groups(v, |_| Some(("bad".into(), 0.2)));
        assert_eq!(merge(r), "hello to tower\ngo go");
    }
    #[test]
    fn recovery_is_bounded_and_keeps_unprocessed_words() {
        let lines = (0..12)
            .flat_map(|i| [item(0, i * 60, "go"), item(32, i * 60, "go")])
            .collect();
        let mut calls = 0;
        let out = recover_groups(lines, |_| {
            calls += 1;
            Some(("go go".into(), 0.98))
        });
        assert_eq!(calls, 8);
        assert_eq!(out.len(), 16);
        assert_eq!(merge(out), ["go go"; 12].join("\n"));
    }
    #[test]
    fn ctc_repeated_characters() {
        let mut data = vec![];
        for id in [1, 1, 0, 1, 2, 2, 1, 0] {
            for k in 0..3 {
                data.push(if k == id { 1. } else { 0. });
            }
        }
        assert_eq!(
            decode(&data, &["".into(), "á".into(), " ".into()]),
            ("áá á".into(), 1.)
        );
    }
}
