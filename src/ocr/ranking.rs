use anyhow::{ensure, Result};
use flate2::read::GzDecoder;
use regex::Regex;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::Path;
use std::sync::LazyLock;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

static WORDS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{L}]+(?:['’][\p{L}]+)*").unwrap());
static HUNGARIAN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-zÁÉÍÓÖŐÚÜŰáéíóöőúüű]+").unwrap());
static CLEAN: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    [
        (r"\r\n?", "\n"),
        (r"[ \t]+", " "),
        (r"\n{3,}", "\n\n"),
        (r"\s+([,.;:!?%)\]}])", "$1"),
        (r"([(\[{])\s+", "$1"),
    ]
    .into_iter()
    .map(|(r, s)| (Regex::new(r).unwrap(), s))
    .collect()
});

pub fn normalize(s: &str) -> String {
    let mut text = s.nfc().collect::<String>();
    for (r, sub) in CLEAN.iter() {
        text = r.replace_all(&text, *sub).into_owned();
    }
    text.trim().to_owned()
}
pub(super) fn consensus(s: &str) -> String {
    s.to_lowercase()
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .collect()
}
// A motorok gyakran külön szónak veszik a parancs jelét vagy a játékosnév aláhúzását.
// Csak parancssorokban javítunk szóközt. A nyers találatok is megmaradnak a jelöltek között.
fn command_spacing(text: &str) -> String {
    static SLASH: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(^|[ \t])/[ \t]+([a-zA-Z])").unwrap());
    static UNDER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"([a-zA-Z0-9])[ \t]*_[ \t]*([a-zA-Z0-9])").unwrap());
    text.split('\n')
        .map(|line| {
            if !line.starts_with('/') || line.starts_with("//") {
                return line.to_string();
            }
            let line = SLASH.replace_all(line, "$1/$2");
            UNDER.replace_all(&line, "${1}_$2").into_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Bucket {
    Header { format: String, version: u8 },
    Words(Vec<String>),
}
#[derive(Default)]
pub struct Dictionary(Vec<HashMap<String, f32>>);
impl Dictionary {
    pub fn load(dir: &Path) -> Result<Self> {
        let mut maps = vec![];
        for name in ["small_hu", "large_en", "large_de", "large_fr", "large_es"] {
            let file = File::open(dir.join(format!("{name}.msgpack.gz")))?;
            let buckets: Vec<Bucket> = rmp_serde::from_read(GzDecoder::new(file))?;
            ensure!(
                matches!(buckets.first(),Some(Bucket::Header{format,version:1}) if format=="cB"),
                "Érvénytelen szótár."
            );
            let mut map = HashMap::new();
            for (i, bucket) in buckets.into_iter().skip(1).enumerate() {
                if let Bucket::Words(words) = bucket {
                    for w in words {
                        map.insert(w, 9. - i as f32 / 100.);
                    }
                }
            }
            maps.push(map);
        }
        Ok(Self(maps))
    }
    fn score(&self, s: &str) -> [f32; 5] {
        let mut sum = [0.; 5];
        let mut n = 0;
        for word in WORDS.find_iter(s) {
            let word = word.as_str().to_lowercase();
            for (v, map) in sum.iter_mut().zip(&self.0) {
                *v += map.get(&word).copied().unwrap_or_default();
            }
            n += 1;
        }
        if n > 0 {
            for x in &mut sum {
                *x /= n as f32;
            }
        }
        sum
    }
    fn accents(&self, word: &str) -> String {
        let mut chars: Vec<_> = word.chars().collect();
        if chars.len() < 3 {
            return word.to_owned();
        }
        let mut groups = vec![];
        for (i, c) in chars.iter().enumerate() {
            let options = match c.to_lowercase().next().unwrap() {
                'a' | 'á' => "aá",
                'e' | 'é' => "eé",
                'i' | 'í' => "ií",
                'o' | 'ó' | 'ö' | 'ő' => "oóöő",
                'u' | 'ú' | 'ü' | 'ű' => "uúüű",
                _ => continue,
            };
            groups.push((
                i,
                if c.is_uppercase() {
                    options.to_uppercase()
                } else {
                    options.to_owned()
                },
            ));
        }
        if groups.is_empty() || groups.len() > 4 || self.0.is_empty() {
            return word.to_owned();
        }
        let freq = |s: &str| {
            self.0[0]
                .get(&s.to_lowercase())
                .copied()
                .unwrap_or_default()
        };
        let base = freq(word);
        let mut best = word.to_owned();
        let mut score = base;
        let count: usize = groups
            .iter()
            .map(|(_, letters)| letters.chars().count())
            .product();
        for mut option in 0..count.min(256) {
            for (i, letters) in &groups {
                let n = letters.chars().count();
                chars[*i] = letters.chars().nth(option % n).unwrap();
                option /= n;
            }
            let candidate = chars.iter().collect::<String>();
            let f = freq(&candidate);
            if f > score {
                score = f;
                best = candidate;
            }
        }
        if score >= (base + 1.2).max(3.) {
            best
        } else {
            word.to_owned()
        }
    }
    pub fn candidate(
        &self,
        raw: &str,
        base: f32,
        engine: &'static str,
        original: bool,
    ) -> Candidate {
        let mut text = normalize(raw);
        let [hu, en, ..] = self.score(&text);
        if (hu > 0. || text.chars().any(|c| "áéíóöőúüűÁÉÍÓÖŐÚÜŰ".contains(c))) && hu + 0.2 >= en
        {
            text = HUNGARIAN
                .replace_all(&text, |c: &regex::Captures| self.accents(&c[0]))
                .into_owned();
        }
        let lang = self.score(&text).into_iter().fold(0., f32::max);
        let n = text.chars().filter(|c| !matches!(c, ' ' | '\n')).count() as f32;
        let shape = text.chars().filter(|c| c.is_alphanumeric()).count() as f32 / n.max(1.) * 0.2
            + n * 0.003;
        let noise =
            (text.matches('\u{fffd}').count() + text.matches("(cid:").count()) as f32 * 0.25;
        Candidate {
            text,
            score: base + (lang / 14.).min(0.45) + shape.min(0.2) - noise,
            engine,
            original,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Candidate {
    pub text: String,
    pub score: f32,
    pub engine: &'static str,
    pub original: bool,
}
pub fn ranked(input: &[Candidate]) -> Vec<Candidate> {
    let mut support: HashMap<String, HashSet<&str>> = HashMap::new();
    let mut out = Vec::new();
    for c in input {
        if c.text.contains('/') {
            let text = command_spacing(&c.text);
            if text != c.text {
                out.push(Candidate {
                    text,
                    score: c.score + 0.03,
                    ..c.clone()
                });
            }
        }
        out.push(c.clone());
    }
    for c in &out {
        support
            .entry(consensus(&c.text))
            .or_default()
            .insert(c.engine);
    }
    for c in &mut out {
        c.score += 0.12 * (support[&consensus(&c.text)].len() - 1).min(2) as f32;
    }
    out.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.original.cmp(&a.original))
            .then((b.engine != "rapidocr").cmp(&(a.engine != "rapidocr")))
    });
    let mut seen = HashSet::new();
    out.retain(|c| !c.text.is_empty() && seen.insert(c.text.clone()));
    out
}
pub fn enough(
    ranked: &[Candidate],
    needed: usize,
    fast: bool,
    multiple: bool,
    windows: bool,
) -> bool {
    if ranked.len() < needed.max(1) || (fast && windows && !multiple) {
        return false;
    }
    let c = &ranked[0];
    let len = c.text.chars().filter(|c| !c.is_whitespace()).count();
    if fast {
        c.score >= 1.55 || len >= 18 && c.score >= 1.45
    } else {
        c.score >= 1.72 || len >= 24 && c.score >= 1.56
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn c(text: &str, engine: &'static str, score: f32) -> Candidate {
        Candidate {
            text: text.into(),
            engine,
            score,
            original: true,
        }
    }
    #[test]
    fn contractions_and_lines() {
        assert_eq!(
            WORDS
                .find_iter("Don't rush B; ő vár. Ångström.")
                .map(|m| m.as_str())
                .collect::<Vec<_>>(),
            ["Don't", "rush", "B", "ő", "vár", "Ångström"]
        );
        assert_eq!(
            normalize("  Hé   \t ,  világ !\r\n\n\n( itt )"),
            "Hé, világ!\n\n(itt)"
        );
    }
    #[test]
    fn command_boundaries() {
        assert_eq!(
            command_spacing("/ tell Alex _ 12 text\n/tp a _b / fly"),
            "/tell Alex_12 text\n/tp a_b /fly"
        );
        assert_eq!(
            command_spacing("5 / 2 A _ B\n// cmd\nhttps://example.test/x"),
            "5 / 2 A _ B\n// cmd\nhttps://example.test/x"
        );
        let original = c("/ tp Fox _2", "en-US", 1.4);
        let results = ranked(&[
            original,
            c("/tp Fox_ 2", "rapidocr", 1.4),
            c("/t p Fox 2", "hu-HU", 1.5),
        ]);
        assert_eq!(results[0].text, "/tp Fox_2");
        assert!(results.iter().any(|c| c.text == "/ tp Fox _2"));
    }
    #[test]
    fn independent_engines() {
        let mut v = vec![c("Hűvös ii idő", "rapidocr", 1.58); 20];
        assert_eq!(ranked(&v)[0].score, 1.58);
        v.push(c("Hűvös idő", "hu-HU", 1.51));
        v.push(c("Hüvös idö", "rapidocr", 1.49));
        assert_eq!(ranked(&v)[0].text, "Hűvös idő");
        assert_eq!(ranked(&v).len(), 3);
        assert!(!enough(&ranked(&v), 1, true, false, true));
        assert!(enough(&ranked(&v), 1, true, true, true));
    }
    #[test]
    fn fast_pass_thresholds_and_optional_windows_ocr() {
        let list: Vec<_> = (0..6)
            .map(|i| c(&format!("Következő {i}"), "rapidocr", 1.8))
            .collect();
        assert!(enough(&list, 5, true, false, false));
        assert!(!enough(&list, 5, true, false, true));
        assert!(!enough(&list[..4], 5, true, true, true));
        assert!(enough(&list, 5, false, false, true));
        assert!(!enough(&[], 0, true, false, false));
    }
    #[test]
    fn preserve_case() {
        let d = Dictionary(vec![HashMap::from([("hűvös".to_string(), 4.4)])]);
        assert_eq!(d.accents("HUVOS"), "HŰVÖS");
        assert_eq!(d.accents("Huvos"), "Hűvös");
        assert_eq!(d.accents("HP"), "HP");
        assert_eq!(d.accents("aeiou"), "aeiou");
    }
}
