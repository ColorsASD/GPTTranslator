//! Tartalommentes GPTTranslator napló olvasása idővonalként vagy összesítésként.
#[path = "../fields.rs"]
mod fields;
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, Local, SecondsFormat};
use fields::*;
use regex::Regex;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

const LIMIT: usize = 64 * 1024;
static STAMP: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,6})?(?:Z|[+-][0-9]{2}:[0-9]{2})$").unwrap()
});
fn request_id(id: &str) -> Option<String> {
    (id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())).then(|| id.to_ascii_lowercase())
}
struct Options {
    dir: PathBuf,
    request: Option<String>,
    minimum: usize,
    last: usize,
    summary: bool,
}
fn default_directory() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(p).join("GPTTranslator"))
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default())
                .join(".gpttranslator")
        })
        .join("logs")
}
fn parse(input: impl IntoIterator<Item = String>) -> Result<Options> {
    let mut args = input.into_iter();
    let mut options = Options {
        dir: default_directory(),
        request: None,
        minimum: 0,
        last: 200,
        summary: false,
    };
    while let Some(arg) = args.next() {
        let (key, value) = arg
            .split_once('=')
            .map_or((arg.as_str(), None), |(k, v)| (k, Some(v.to_owned())));
        let mut read = || {
            value
                .clone()
                .or_else(|| args.next())
                .filter(|s| !s.is_empty())
                .context("Hiányzó argumentum.")
        };
        match key {
            "--log-dir" => options.dir = read()?.into(),
            "--request-id" => {
                options.request = Some(
                    request_id(&read()?)
                        .context("A kérésazonosító 32 hexadecimális karakterből álljon.")?,
                )
            }
            "--last" => {
                let n = read()?
                    .parse::<usize>()
                    .context("Az eseményszám egész szám legyen.")?;
                ensure!(
                    (1..=100_000).contains(&n),
                    "Az eseményszám 1 és 100000 között legyen."
                );
                options.last = n;
            }
            "--level" => {
                let level = read()?.to_ascii_uppercase();
                options.minimum = if level == "MIND" {
                    0
                } else {
                    LEVELS
                        .iter()
                        .position(|v| *v == level)
                        .context("Ismeretlen súlyossági szint.")?
                };
            }
            "--summary" if value.is_none() => options.summary = true,
            _ => bail!("Ismeretlen kapcsoló. A használatot a --help kapcsoló mutatja."),
        }
    }
    Ok(options)
}

struct Record {
    timestamp: String,
    level: usize,
    event: String,
    request: Option<String>,
    fields: Value,
}
impl Record {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let raw: Value = serde_json::from_slice(bytes).ok()?;
        let event = raw["event"].as_str().filter(|s| valid(s, 96))?.to_owned();
        let level = LEVELS.iter().position(|&s| s == raw["level"])?;
        let time = raw["timestamp"].as_str().filter(|s| STAMP.is_match(s))?;
        let timestamp = DateTime::parse_from_rfc3339(time)
            .ok()?
            .with_timezone(&Local)
            .to_rfc3339_opts(SecondsFormat::Millis, false);
        Some(Self {
            timestamp,
            level,
            event,
            request: raw["request_id"].as_str().and_then(request_id),
            fields: metadata(&raw),
        })
    }
    fn line(&self) -> String {
        let mut out = format!("{} [{}] {}", self.timestamp, LEVELS[self.level], self.event);
        if let Some(id) = &self.request {
            out.push_str(&format!(" request={id}"));
        }
        for (k, v) in self.fields.as_object().unwrap() {
            let val = if let Some(s) = v.as_str() {
                s.to_owned()
            } else {
                v.to_string()
            };
            out.push_str(&format!(" {k}={val}"));
        }
        out
    }
}
#[derive(Default)]
struct Stats {
    read: usize,
    unreadable: usize,
    skipped: usize,
    errors: usize,
    count: usize,
    timeline: VecDeque<Record>,
    requests: HashSet<String>,
    events: BTreeMap<String, usize>,
}
impl Stats {
    fn accept(&mut self, options: &Options, record: Record) {
        if record.level < options.minimum
            || options.request.is_some() && options.request != record.request
        {
            return;
        }
        if options.summary {
            self.count += 1;
            self.errors += usize::from(record.level >= 3);
            *self.events.entry(record.event).or_default() += 1;
            if let Some(id) = record.request {
                self.requests.insert(id);
            }
        } else {
            if self.timeline.len() >= options.last {
                self.timeline.pop_front();
            }
            self.timeline.push_back(record);
        }
    }
    fn records(&mut self, options: &Options, mut input: impl BufRead) -> io::Result<()> {
        let mut buf = vec![];
        loop {
            buf.clear();
            let size = input
                .by_ref()
                .take(LIMIT as u64 + 1)
                .read_until(b'\n', &mut buf)?;
            if size == 0 {
                break;
            }
            if size > LIMIT {
                if !buf.ends_with(b"\n") {
                    input.skip_until(b'\n')?;
                }
                self.skipped += 1;
                continue;
            }
            if buf.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if let Some(record) = Record::parse(&buf) {
                self.accept(options, record);
            } else {
                self.skipped += 1;
            }
        }
        Ok(())
    }
    fn inspect(options: &Options) -> Self {
        let mut stats = Self::default();
        for path in paths(&options.dir) {
            match File::open(path) {
                Ok(f) => {
                    stats.read += 1;
                    if stats.records(options, BufReader::new(f)).is_err() {
                        stats.unreadable += 1;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(_) => stats.unreadable += 1,
            }
        }
        stats
    }
    fn print(self, summary: bool) -> Result<()> {
        if self.skipped > 0 {
            eprintln!("Kihagyott hibás vagy hiányos sorok: {}.", self.skipped);
        }
        if self.unreadable > 0 {
            eprintln!("Nem olvasható naplófájlok: {}.", self.unreadable);
        }
        ensure!(
            self.read > 0,
            "Nem található olvasható eseménynapló a megadott könyvtárban."
        );
        if summary {
            println!(
                "Események: {}\nHibák (ERROR/CRITICAL): {}\nKérések: {}",
                self.count,
                self.errors,
                self.requests.len()
            );
            for (event, count) in self.events {
                println!("{event}: {count}");
            }
        } else if self.timeline.is_empty() {
            println!("Nincs a szűrésnek megfelelő esemény.");
        } else {
            for record in self.timeline {
                println!("{}", record.line());
            }
        }
        Ok(())
    }
}
fn paths(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|f| {
            let s = f.file_name().to_string_lossy().to_ascii_lowercase();
            s.starts_with("gpttranslator.migrated-") && s.ends_with(".jsonl")
        })
        .map(|f| f.path())
        .collect();
    out.sort();
    for file in [OLD, LOG] {
        for n in (0..=5).rev() {
            out.push(dir.join(filename(file, n)));
        }
    }
    out
}
fn main() -> std::process::ExitCode {
    if std::env::args().skip(1).any(|s| s == "--help" || s == "-h") {
        println!("GPTTranslator eseménynapló\nread-diagnostics [--log-dir mappa] [--last N] [--level mind|DEBUG|INFO|WARNING|ERROR|CRITICAL] [--request-id azonosító] [--summary]\nAz idővonal alapértelmezésben a legutóbbi 200 eseményt mutatja. Az összesítés a teljes szűrt naplót számolja.");
        return std::process::ExitCode::SUCCESS;
    }
    let opts = match parse(std::env::args().skip(1)) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("{e}");
            return 2.into();
        }
    };
    if let Err(e) = Stats::inspect(&opts).print(opts.summary) {
        eprintln!("{e}");
        return std::process::ExitCode::FAILURE;
    }
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const KEY: &str = "a12b3456789c01234567890123456789";
    fn line(event: &str, level: &str) -> String {
        format!(
            "{}\n",
            json!({"event":event,"level":level,"timestamp":"2026-03-20T08:03:00.333220Z",
            "request_id":KEY,"message":"titkos adat","text_length":42,"reason":"timeout","busy":true})
        )
    }
    fn args(s: &str) -> Options {
        parse(s.split_whitespace().map(str::to_string)).unwrap()
    }
    #[test]
    fn bounds() {
        for value in [
            "--last 0",
            "--last 100001",
            "--last x",
            "--last",
            "--level unknown",
            "--request-id bad",
            "--summary=1",
            "--other",
        ] {
            assert!(parse(value.split_whitespace().map(str::to_string)).is_err());
        }
        assert_eq!(args("--last=100000 --level=mind").last, 100000);
        assert!(args("").dir.ends_with("logs"));
    }
    #[test]
    fn archives_and_limits() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = args("--last 3");
        options.dir = dir.path().to_owned();
        assert_eq!(Stats::inspect(&options).read, 0);
        for (i, name) in [
            "gpttranslator.migrated-001.jsonl",
            OLD,
            "gpttranslator.jsonl.4",
            "gpttranslator.jsonl.1",
            LOG,
        ]
        .iter()
        .enumerate()
        {
            fs::write(dir.path().join(name), line(&format!("step.{i}"), "INFO")).unwrap();
        }
        let stats = Stats::inspect(&options);
        assert_eq!(stats.read, 5);
        assert_eq!(
            stats.timeline.iter().map(|r| &r.event).collect::<Vec<_>>(),
            ["step.2", "step.3", "step.4"]
        );
        assert!(dir.path().join(OLD).exists());
    }
    #[test]
    fn filter_and_summary() {
        let options = args(&format!(
            "--level error --last 1 --summary --request-id {}",
            KEY.to_uppercase()
        ));
        let mut stats = Stats::default();
        for level in LEVELS {
            stats
                .records(&options, line("request.failed", level).as_bytes())
                .unwrap();
        }
        stats
            .records(&options, line("other", "ERROR").replace(KEY, "").as_bytes())
            .unwrap();
        assert_eq!(stats.events["request.failed"], 2);
        assert_eq!((stats.count, stats.errors, stats.requests.len()), (2, 2, 1));
    }
    #[test]
    fn privacy_and_invalid_records() {
        let mut stats = Stats::default();
        let mut bytes = vec![b'x'; LIMIT * 5];
        bytes.extend(b"\n{invalid}\n\xff\n \n");
        let input = line("privacy.safe", "INFO");
        for bad in [
            input.replace("privacy.safe", "private data"),
            input.replace("INFO", "secret"),
            input.replace(".333220Z", ""),
            input.replace("2026-03", "2026-00"),
        ] {
            bytes.extend_from_slice(bad.as_bytes());
        }
        bytes.extend_from_slice(input.as_bytes());
        stats.records(&args(""), &bytes[..]).unwrap();
        assert_eq!(stats.skipped, 7);
        assert_eq!(stats.timeline.len(), 1);
        let text = stats.timeline[0].line();
        assert!(!text.contains("titkos"));
        for good in [
            ".333",
            "privacy.safe",
            "busy=true",
            "text_length=42",
            "reason=timeout",
            KEY,
        ] {
            assert!(text.contains(good));
        }
    }
}
