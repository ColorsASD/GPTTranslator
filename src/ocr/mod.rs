mod accents;
mod filters;
pub mod models;
mod ranking;
mod rapid;
mod windows_ocr;
use anyhow::{ensure, Context, Result};
use image::RgbImage;
use ranking::{enough, ranked, Dictionary};
use rapid::Rapid;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, Sender},
    Arc,
};
use std::thread;
use std::time::{Duration, Instant};
use windows_ocr::Recognizers;
use windows_sys::Win32::System::Threading::*;

pub struct Engine {
    rapid: Rapid,
    win: Recognizers,
    dictionary: Dictionary,
}
pub fn check_marks(png: &[u8]) -> Result<Option<String>> {
    let image = filters::decode(png)?;
    Ok(accents::resolve(&image, "Ó Ú ó ú", &["Ö Ü ö ü"]))
}
impl Engine {
    pub fn new(models: &Path, data: &Path, online: bool) -> Result<Self> {
        Self::open(models, data, online, &AtomicBool::new(false), &|_, _| {})
    }
    fn open(
        models: &Path,
        data: &Path,
        online: bool,
        stop: &AtomicBool,
        progress: &models::Progress<'_>,
    ) -> Result<Self> {
        let win = Recognizers::new();
        let rapid = Rapid::new(models, online, stop, progress)?;
        let dictionary = Dictionary::load(data)?;
        Ok(Self {
            rapid,
            win,
            dictionary,
        })
    }
    pub fn probe(&mut self, bytes: &[u8]) -> Result<(String, String)> {
        let img = filters::decode(bytes)?;
        let a = self
            .rapid
            .read(&img, true, &AtomicBool::new(false))?
            .context("Az ONNX próba nem talált szöveget.")?
            .0;
        let b = self
            .win
            .read(&img)?
            .into_iter()
            .find(|x| x.0 == "en-US")
            .context("A Windows angol OCR nem érhető el.")?
            .1;
        Ok((a, b))
    }
    fn extract(
        &mut self,
        img: RgbImage,
        stop: &AtomicBool,
        mut trace: impl FnMut(&'static str, usize, u64),
    ) -> Result<Vec<String>> {
        let mut variants = filters::Variants::new(img);
        let mut seen = HashSet::new();
        let mut candidates = vec![];
        let mut result = vec![];
        for (i, &name) in filters::ORDER.iter().enumerate() {
            ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
            let start = Instant::now();
            let image = variants.get(i);
            if !seen.insert(crate::config::hash(image.as_raw())) {
                continue;
            }
            if let Some((s, confidence)) = self.rapid.read(&image, i == 0 || i == 2, stop)? {
                candidates.push(self.dictionary.candidate(
                    &s,
                    0.8 + confidence * 0.2,
                    "rapidocr",
                    i == 0,
                ));
            }
            ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
            if matches!(i, 0 | 2 | 4 | 7) {
                for (lang, s) in self.win.read(&image).unwrap_or_default() {
                    candidates.push(self.dictionary.candidate(&s, 1., lang, i == 0));
                }
            }
            result = ranked(&candidates);
            trace(name, result.len(), start.elapsed().as_millis() as u64);
            let multiple = candidates.iter().any(|c| c.engine != candidates[0].engine);
            if enough(&result, 5, i < 5, multiple, !self.win.engines.is_empty()) {
                break;
            }
            thread::sleep(Duration::from_millis(12));
        }
        ensure!(
            !result.is_empty(),
            "A képről nem sikerült kiolvasni olvasható szöveget."
        );
        let mut readings: Vec<_> = result.into_iter().take(5).map(|c| c.text).collect();
        let alternatives: Vec<_> = readings.iter().skip(1).map(String::as_str).collect();
        if let Some(text) = accents::resolve(variants.original(), &readings[0], &alternatives) {
            readings.retain(|other| other != &text);
            readings.insert(0, text);
            readings.truncate(5);
        }
        Ok(readings)
    }
    #[cfg(test)]
    pub fn recognize(&mut self, bytes: &[u8]) -> Result<Vec<String>> {
        self.extract(
            filters::decode(bytes)?,
            &AtomicBool::new(false),
            |_, _, _| {},
        )
    }
}

pub enum Response {
    Model(String, &'static str, usize),
    Engine(String, &'static str, u64),
    Progress(String, &'static str, usize, u64),
    Done(String, Result<Vec<String>>),
}
pub struct Worker {
    send: Option<Sender<(String, Vec<u8>)>>,
    pub receive: Receiver<Response>,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}
impl Worker {
    pub fn new(models: PathBuf, data: PathBuf, online: bool) -> Result<Self> {
        let (send, requests) = mpsc::channel::<(String, Vec<u8>)>();
        let (answers, receive) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let handle = thread::Builder::new()
            .name("GPTTranslator OCR".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                unsafe {
                    SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                }
                let mut engine = None;
                while let Ok((id, bytes)) = requests.recv() {
                    if cancelled.load(Ordering::Relaxed) {
                        break;
                    }
                    let result = (|| -> Result<_> {
                        let img = filters::decode(&bytes)?;
                        if engine.is_none() {
                            let started = Instant::now();
                            let state = |event| {
                                let _ = answers.send(Response::Engine(
                                    id.clone(),
                                    event,
                                    started.elapsed().as_millis() as u64,
                                ));
                            };
                            state("ocr.engine_initializing");
                            let opened = Engine::open(
                                &models,
                                &data,
                                online,
                                &cancelled,
                                &|event, attempt| {
                                    let _ =
                                        answers.send(Response::Model(id.clone(), event, attempt));
                                },
                            )
                            .inspect_err(|_| state("ocr.engine_initialization_failed"))?;
                            state("ocr.engine_ready");
                            engine = Some(opened);
                        }
                        engine
                            .as_mut()
                            .unwrap()
                            .extract(img, &cancelled, |stage, n, ms| {
                                let _ = answers.send(Response::Progress(id.clone(), stage, n, ms));
                            })
                    })();
                    if answers.send(Response::Done(id, result)).is_err() {
                        break;
                    }
                }
            })?;
        Ok(Self {
            send: Some(send),
            receive,
            stop,
            handle: Some(handle),
        })
    }
    pub fn request(&self, id: String, bytes: Vec<u8>) -> Result<()> {
        self.send
            .as_ref()
            .context("Az OCR háttérszála leállt.")?
            .send((id, bytes))
            .map_err(|_| anyhow::anyhow!("Az OCR háttérszála leállt."))
    }
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.send.take();
    }
    pub fn finished(&self) -> bool {
        self.handle.as_ref().is_none_or(|t| t.is_finished())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
        if let Some(t) = self.handle.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn worker_handles_malformed_input_and_closes_without_model() {
        use super::*;
        let t = tempfile::tempdir().unwrap();
        let mut worker = Worker::new(t.path().into(), t.path().into(), false).unwrap();
        for id in ["first", "second"] {
            worker.request(id.into(), vec![1, 2, 3]).unwrap();
            let answer = worker.receive.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(matches!(answer,Response::Done(key,Err(_)) if key==id));
        }
        worker.shutdown();
        assert!(worker.request("third".into(), vec![]).is_err());
        assert!(worker.receive.recv_timeout(Duration::from_secs(5)).is_err());
        drop(worker);
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 0);
    }
    fn distance(left: &str, right: &str) -> usize {
        let mut row: Vec<_> = (0..=right.chars().count()).collect();
        for (i, x) in left.chars().enumerate() {
            let mut last = row[0];
            row[0] = i + 1;
            for (j, y) in right.chars().enumerate() {
                let prev = row[j + 1];
                row[j + 1] = (last + usize::from(x != y)).min(row[j] + 1).min(prev + 1);
                last = prev;
            }
        }
        *row.last().unwrap()
    }
    const BENCHMARKS: [(&str, &str, usize); 2] = [
        (
            "rustocr.json",
            include_str!("../../tests/fixtures/ocr.json"),
            19,
        ),
        (
            "rustocr-additional.json",
            include_str!("../../tests/fixtures/ocr-additional.json"),
            15,
        ),
    ];
    #[test]
    fn reference_distance() {
        let mut names = std::collections::BTreeSet::new();
        for (_, source, total) in BENCHMARKS {
            let cases: serde_json::Value = serde_json::from_str(source).unwrap();
            assert_eq!(
                cases["baseline"],
                "11cadcddcb0d8e07bf3c5a41034aad9003b1d3fe"
            );
            let samples = cases["samples"].as_array().unwrap();
            assert_eq!(samples.len(), total);
            for sample in samples {
                let expected = sample["expected"].as_str().unwrap();
                assert!(names.insert(sample["name"].as_str().unwrap().to_owned()));
                assert_eq!(sample["expected_characters"], expected.chars().count());
                assert_eq!(
                    distance(expected, sample["actual"].as_str().unwrap()),
                    sample["character_errors"].as_u64().unwrap() as usize
                );
            }
        }
    }
    #[test]
    #[ignore = "Ellenőrzött tesztmodelleket és Windows OCR-t igényel."]
    fn benchmark() {
        use super::*;
        let root = PathBuf::from(std::env::var("GPT_BENCH").unwrap());
        let rt = crate::runtime::Runtime::prepare().unwrap();
        rt.configure().unwrap();
        let models = std::env::var_os("GPT_OCR_MODELS")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("models"));
        let mut engine = Engine::new(&models, &rt.path.join("data"), false).unwrap();
        for (filename, source, total) in BENCHMARKS {
            benchmark_set(&mut engine, &root.join(filename), source, total);
        }
    }
    fn benchmark_set(
        engine: &mut super::Engine,
        path: &std::path::Path,
        source: &str,
        total: usize,
    ) {
        use super::*;
        use serde_json::{json, Value};
        let input: Value = serde_json::from_str(source).unwrap();
        assert_eq!(input["samples"].as_array().unwrap().len(), total);
        let started = Instant::now();
        let mut samples = vec![];
        let (mut errors, mut exact, mut characters, mut regressions) = (0, 0, 0, vec![]);
        for entry in input["samples"].as_array().unwrap() {
            let name = entry["name"].as_str().unwrap();
            let bytes = std::fs::read(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("tests/fixtures/ocr")
                    .join(format!("{name}.png")),
            )
            .unwrap();
            let start = Instant::now();
            let result = engine.recognize(&bytes).unwrap();
            let expected = entry["expected"].as_str().unwrap();
            let count = distance(expected, &result[0]);
            errors += count;
            characters += expected.chars().count();
            exact += usize::from(count == 0);
            if count > entry["character_errors"].as_u64().unwrap() as usize {
                regressions.push(name);
            }
            let sample = json!({"name":name,"actual":result[0],"expected":entry["expected"],"exact":entry["expected"]==result[0],
                "character_errors":count,"candidates":result,"seconds":start.elapsed().as_secs_f64()});
            println!("{sample}");
            samples.push(sample);
        }
        let output = json!({"seconds":started.elapsed().as_secs_f64(),"exact":exact,"characters":characters,"character_errors":errors,"regressions":regressions,"samples":samples});
        std::fs::write(path, serde_json::to_vec_pretty(&output).unwrap()).unwrap();
        assert!(
            regressions.is_empty(),
            "Romlott a felismerés: {regressions:?}"
        );
    }
}
