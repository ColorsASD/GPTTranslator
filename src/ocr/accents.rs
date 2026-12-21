//! Az OCR a kettős éles ékezetet néha egyetlen vonásnak vagy két pontnak látja.
//! Csak egysoros, jól elkülöníthető betűknél, egymásnak ellentmondó
//! olvasatok esetén használjuk az eredeti kép két ferde vonását.
use super::filters::luma;
use image::RgbImage;

#[derive(Debug)]
struct Part {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
}
impl Part {
    fn height(&self) -> usize {
        self.bottom - self.top + 1
    }
    fn slanted(&self, mask: &[bool], width: usize) -> bool {
        let middle = |y| {
            let row = &mask[y * width + self.left..=y * width + self.right];
            row.iter().position(|v| *v).unwrap() + row.iter().rposition(|v| *v).unwrap()
        };
        // A felső és alsó sor középvonalának kétszerese, kerekítés nélkül.
        middle(self.top) >= middle(self.bottom) + 2
    }
}

fn double_marks(img: &RgbImage, letters: usize) -> Option<Vec<bool>> {
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w < 8 || h < 10 || w * h > 1_000_000 || letters == 0 || letters > 240 {
        return None;
    }
    let bg = luma(img.get_pixel(0, 0));
    // Szoros betűköznél az élsimítás összekötheti a betűket.
    [112, 232]
        .into_iter()
        .find_map(|threshold| segment(img, letters, w, h, bg, threshold))
}
fn segment(
    img: &RgbImage,
    letters: usize,
    w: usize,
    h: usize,
    bg: u8,
    threshold: u8,
) -> Option<Vec<bool>> {
    let dark = bg < 128;
    let mask: Vec<bool> = img
        .pixels()
        .map(|p| {
            let v = luma(p);
            if dark {
                v.saturating_sub(bg) >= threshold
            } else {
                bg.saturating_sub(v) >= threshold
            }
        })
        .collect();
    if mask[..w].contains(&true)
        || mask[(h - 1) * w..].contains(&true)
        || mask.chunks_exact(w).any(|line| line[0] || line[w - 1])
    {
        return None;
    }
    let mut unseen = mask.clone();
    let mut pieces = vec![];
    let mut todo = vec![];
    for start in 0..unseen.len() {
        if !unseen[start] {
            continue;
        }
        if pieces.len() >= 4 * letters {
            return None;
        }
        unseen[start] = false;
        todo.push(start);
        let mut part = Part {
            left: w,
            right: 0,
            top: h,
            bottom: 0,
        };
        while let Some(i) = todo.pop() {
            let (x, y) = (i % w, i / w);
            part.left = part.left.min(x);
            part.right = part.right.max(x);
            part.top = part.top.min(y);
            part.bottom = part.bottom.max(y);
            // A szélen nincs előtér, ezért a szomszédok a képen belül vannak.
            for j in [
                i - w - 1,
                i - w,
                i - w + 1,
                i - 1,
                i + 1,
                i + w - 1,
                i + w,
                i + w + 1,
            ] {
                if unseen[j] {
                    unseen[j] = false;
                    todo.push(j);
                }
            }
        }
        pieces.push(part);
    }
    let tallest = pieces.iter().map(Part::height).max()?;
    let mut bodies: Vec<_> = pieces
        .iter()
        .filter(|p| p.height() * 2 >= tallest)
        .collect();
    if bodies.len() != letters || tallest < 10 {
        return None;
    }
    bodies.sort_by_key(|p| p.left);
    let common = bodies.iter().map(|p| p.top).max()?;
    if !bodies.iter().all(|p| p.bottom >= common) {
        return None;
    }
    Some(
        bodies
            .into_iter()
            .map(|base| {
                let mut marks = pieces.iter().filter(|p| {
                    p.bottom + 1 < base.top
                        && (base.top - p.bottom) * 3 <= base.height() + 3
                        && p.height() >= 3
                        && p.height() * 2 <= base.height()
                        && p.left >= base.left.saturating_sub(1)
                        && p.right <= base.right + 1
                });
                let (Some(a), Some(b), None) = (marks.next(), marks.next(), marks.next()) else {
                    return false;
                };
                a.top.abs_diff(b.top) <= 1
                    && a.bottom.abs_diff(b.bottom) <= 1
                    && a.slanted(&mask, w)
                    && b.slanted(&mask, w)
            })
            .collect(),
    )
}

pub(super) fn resolve(img: &RgbImage, first: &str, alternatives: &[&str]) -> Option<String> {
    if !first.contains(['ó', 'ö', 'ú', 'ü', 'Ó', 'Ö', 'Ú', 'Ü'])
        || !first
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '.' | ','))
    {
        return None;
    }
    let mut chars: Vec<_> = first.chars().collect();
    let mut disputed = vec![];
    let word = super::ranking::consensus(first);
    for &other in alternatives {
        if chars.len() != other.chars().count() || word != super::ranking::consensus(other) {
            continue;
        }
        for (i, (&a, b)) in chars.iter().zip(other.chars()).enumerate() {
            let new = match (a, b) {
                ('ó', 'ö' | 'ő') | ('ö', 'ó' | 'ő') => 'ő',
                ('ú', 'ü' | 'ű') | ('ü', 'ú' | 'ű') => 'ű',
                ('Ó', 'Ö' | 'Ő') | ('Ö', 'Ó' | 'Ő') => 'Ő',
                ('Ú', 'Ü' | 'Ű') | ('Ü', 'Ú' | 'Ű') => 'Ű',
                _ => continue,
            };
            disputed.push((i, new));
        }
    }
    if disputed.is_empty() {
        return None;
    }
    let letters: Vec<_> = chars
        .iter()
        .enumerate()
        .filter(|(_, c)| c.is_alphabetic())
        .map(|(i, _)| i)
        .collect();
    let marks = double_marks(img, letters.len())?;
    for (i, new) in disputed {
        if letters.binary_search(&i).is_ok_and(|idx| marks[idx]) {
            chars[i] = new;
        }
    }
    let text = chars.into_iter().collect::<String>();
    (text != first).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn skip_ambiguous_layouts_and_commands() {
        let img = super::super::filters::decode(include_bytes!(
            "../../tests/fixtures/ocr/holdout_flag.png"
        ))
        .unwrap();
        for text in [
            "Ó",
            "Ó\nmár a piros zászlónál vár.",
            "/Ó már a piros zászlónál vár.",
            "Ó már a piros zászlónál vár. X",
        ] {
            assert_eq!(resolve(&img, text, &[&text.replace('Ó', "Ö")]), None);
        }
        let blank = RgbImage::new(200, 40);
        assert_eq!(resolve(&blank, "Ö", &["Ó"]), None);
    }
    #[test]
    fn verify_disputed_acute_marks_in_both_polarities() {
        for (bytes, expected) in [
            (
                include_bytes!("../../tests/fixtures/ocr/hu_diagnostic.png").as_slice(),
                "Árvíztűrő tükörfúrógép",
            ),
            (
                include_bytes!("../../tests/fixtures/ocr/holdout_flag.png").as_slice(),
                "Ő már a piros zászlónál vár.",
            ),
        ] {
            let mut img = super::super::filters::decode(bytes).unwrap();
            let acute = expected
                .replace(['ö', 'ő'], "ó")
                .replace(['ü', 'ű'], "ú")
                .replace('Ő', "Ó");
            let dots = expected
                .replace(['ó', 'ő'], "ö")
                .replace(['ú', 'ű'], "ü")
                .replace('Ő', "Ö");
            for _ in 0..2 {
                let first = expected
                    .replace('ű', "ú")
                    .replace('ő', "ó")
                    .replace('Ő', "Ó");
                assert_eq!(
                    resolve(&img, &first, &[&dots, &acute]).as_deref(),
                    Some(expected),
                    "{:?}",
                    double_marks(&img, first.chars().filter(|c| c.is_alphabetic()).count())
                );
                assert_eq!(resolve(&img, expected, &[&dots, &acute]), None);
                assert_eq!(resolve(&img, &first, &["teljesen más szöveg"]), None);
                assert_eq!(resolve(&img, &first, &[&first]), None);
                image::imageops::invert(&mut img);
            }
        }
    }
}
