use crate::{config, fields::*};
use chrono::{Local, SecondsFormat};
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Instant;
use windows_sys::Win32::{
    Foundation::{CloseHandle, FILETIME},
    System::{ProcessStatus::*, SystemInformation::*, Threading::*},
};

const LIMIT: u64 = 5 * 1024 * 1024;

fn rotate(dir: &Path) -> io::Result<()> {
    for i in (0..5).rev() {
        let path = dir.join(filename(LOG, i));
        if path.is_file() {
            fs::rename(path, dir.join(filename(LOG, i + 1)))?;
        }
    }
    Ok(())
}
fn import_old(dir: &Path) {
    for i in (0..=5).rev() {
        let p = dir.join(filename(OLD, i));
        let Ok(m) = p.metadata() else { continue };
        let Ok(time) = m.modified().and_then(|t| {
            t.duration_since(std::time::UNIX_EPOCH)
                .map_err(io::Error::other)
        }) else {
            continue;
        };
        let Ok(data) = fs::read(&p) else { continue };
        let to = dir.join(format!(
            "gpttranslator.migrated-{:020}-{:02}-{}.jsonl",
            time.as_nanos(),
            5 - i,
            config::hash(&data)
        ));
        if !to.exists() && fs::read(&p).is_ok_and(|bytes| bytes == data) {
            let _ = fs::rename(&p, to);
        }
    }
}
// A lemezművelet és a JSON kódolása is a naplózó szálon marad.
fn write_records(dir: &Path, events: impl IntoIterator<Item = Value>, lost: &AtomicU64) {
    let _ = fs::create_dir_all(dir);
    import_old(dir);
    let path = dir.join(LOG);
    let mut size = path.metadata().map_or(0, |m| m.len());
    let mut file = None;
    let mut failures = 0u64;
    let mut append = |value: &Value| -> io::Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        if size != 0 && size + line.len() as u64 > LIMIT {
            file = None;
            rotate(dir)?;
            size = 0;
        }
        if file.is_none() {
            fs::create_dir_all(dir)?;
            file = Some(OpenOptions::new().create(true).append(true).open(&path)?);
        }
        let output = file.as_mut().unwrap();
        if let Err(e) = output.write_all(&line) {
            let _ = output.set_len(size);
            file = None;
            return Err(e);
        }
        size += line.len() as u64;
        Ok(())
    };
    for event in events {
        if append(&event).is_err() {
            failures = failures.saturating_add(1);
            continue;
        }
        let warning = |name: &str, key: &str, count: u64| {
            let mut record = json!({"event":name,"level":"WARNING","timestamp":Local::now().to_rfc3339_opts(SecondsFormat::Millis,false),
                "thread_id":unsafe{GetCurrentThreadId()}});
            for field in [
                "schema_version",
                "monotonic_ms",
                "session_id",
                "app_version",
                "pid",
            ] {
                record[field] = event[field].clone();
            }
            record[key] = json!(count);
            record
        };
        if failures > 0
            && append(&warning(
                "diagnostics.write_recovered",
                "write_failures",
                failures,
            ))
            .is_ok()
        {
            failures = 0;
        }
        let dropped = lost.swap(0, Ordering::Relaxed);
        if dropped > 0
            && append(&warning(
                "diagnostics.queue_dropped",
                "dropped_count",
                dropped,
            ))
            .is_err()
        {
            lost.fetch_add(dropped, Ordering::Relaxed);
            failures = failures.saturating_add(1);
        }
    }
}

pub struct Log {
    session: String,
    start: Instant,
    tx: Option<SyncSender<Value>>,
    handle: Option<JoinHandle<()>>,
    lost: Arc<AtomicU64>,
}
impl Log {
    pub fn new(root: &Path) -> Self {
        let dir = root.join("logs");
        let (tx, rx) = sync_channel(4096);
        let lost = Arc::new(AtomicU64::default());
        let counter = lost.clone();
        let handle = thread::Builder::new()
            .name("diagnosztika".into())
            .spawn(move || write_records(&dir, rx, &counter))
            .ok();
        Self {
            session: config::id(),
            start: Instant::now(),
            tx: Some(tx),
            handle,
            lost,
        }
    }
    pub fn start(root: &Path) -> Arc<Self> {
        static INSTALL: std::sync::Once = std::sync::Once::new();
        static CURRENT: std::sync::Mutex<std::sync::Weak<Log>> =
            std::sync::Mutex::new(std::sync::Weak::new());
        let log = Arc::new(Self::new(root));
        if let Ok(mut current) = CURRENT.lock() {
            *current = Arc::downgrade(&log);
        }
        INSTALL.call_once(|| {
            let original = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                let active = CURRENT
                    .try_lock()
                    .ok()
                    .and_then(|current| current.upgrade());
                if let Some(log) = active {
                    log.record(
                        "CRITICAL",
                        "rust.panic",
                        "",
                        json!({"source":"rust","line_number":info.location().map(|l|l.line())}),
                    );
                }
                original(info);
            }));
        });
        log.event(
            "diagnostics.session_started",
            "",
            json!({"mode":"automatic"}),
        );
        log
    }
    pub fn event(&self, name: &str, id: &str, fields: Value) {
        self.record("INFO", name, id, fields);
    }
    pub fn record(&self, level: &str, name: &str, id: &str, fields: Value) {
        if !valid(name, 96) || !LEVELS.contains(&level) {
            return;
        }
        let mut v = json!({"schema_version":1,"timestamp":Local::now().to_rfc3339_opts(SecondsFormat::Millis,false),
            "monotonic_ms":self.start.elapsed().as_millis(),"session_id":self.session,"app_version":config::VERSION,
            "pid":std::process::id(),"thread_id":unsafe{GetCurrentThreadId()},"event":name,"level":level});
        if let Ok(key) = uuid::Uuid::parse_str(id) {
            v["request_id"] = json!(key.simple().to_string());
        }
        v.as_object_mut()
            .unwrap()
            .extend(metadata(&fields).as_object().unwrap().clone());
        if self.tx.as_ref().is_some_and(|tx| tx.try_send(v).is_err()) {
            self.lost.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn page(&self, entries: &Value, id: &str, last: &mut u64) {
        for entry in entries.as_array().into_iter().flatten().take(100) {
            let seq = entry["seq"].as_u64().unwrap_or_default();
            if seq <= *last || !entry["fields"].is_object() {
                continue;
            }
            *last = seq;
            if let Some(event) = entry["event"]
                .as_str()
                .filter(|s| valid(s, 80) && !s.contains([':', '-']))
            {
                self.event(&format!("page.{event}"), id, entry["fields"].clone());
            }
        }
    }
}
impl Drop for Log {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(t) = self.handle.take() {
            let _ = t.join();
        }
    }
}
fn ticks(t: FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime)
}
#[derive(Default)]
pub struct Resources {
    previous: [Option<(u32, u64, f64, Instant)>; 2],
}
impl Resources {
    pub fn snapshot(&mut self, renderer: u32) -> Value {
        let cpus = std::thread::available_parallelism().map_or(1, |v| v.get());
        let mut result = json!({"renderer_pid":renderer,"cpu_count":cpus});
        unsafe {
            let mut mem = MEMORYSTATUSEX {
                dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem) != 0 {
                result["system_memory_total_bytes"] = json!(mem.ullTotalPhys);
                result["system_memory_available_bytes"] = json!(mem.ullAvailPhys);
                result["system_memory_load_percent"] = json!(mem.dwMemoryLoad);
            }
            for (i, pid, prefix) in [
                (0, std::process::id(), "process"),
                (1, renderer, "renderer"),
            ] {
                if pid == 0 {
                    continue;
                }
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, 0, pid);
                if h.is_null() {
                    continue;
                }
                let mut m = PROCESS_MEMORY_COUNTERS_EX::default();
                m.cb = std::mem::size_of_val(&m) as u32;
                if GetProcessMemoryInfo(h, (&mut m as *mut PROCESS_MEMORY_COUNTERS_EX).cast(), m.cb)
                    != 0
                {
                    result[format!("{prefix}_memory_bytes")] = json!(m.WorkingSetSize);
                    result[if i == 0 {
                        "private_memory_bytes"
                    } else {
                        "renderer_private_memory_bytes"
                    }] = json!(m.PrivateUsage);
                }
                let [mut start, mut end, mut kernel, mut user] = [FILETIME::default(); 4];
                if GetProcessTimes(h, &mut start, &mut end, &mut kernel, &mut user) != 0 {
                    let seconds = (ticks(kernel) + ticks(user)) as f64 / 1e7;
                    result[format!("{prefix}_cpu_seconds")] = json!(seconds);
                    if let Some((old, created, old_s, at)) =
                        self.previous[i].replace((pid, ticks(start), seconds, Instant::now()))
                    {
                        if old == pid && created == ticks(start) && seconds >= old_s {
                            let elapsed = at.elapsed().as_secs_f64().max(0.001);
                            result[format!("{prefix}_cpu_percent")] =
                                json!(((seconds - old_s) * 100. / elapsed / cpus as f64).min(100.));
                        }
                    }
                }
                CloseHandle(h);
            }
        }
        result
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn privacy_and_sequence() {
        let t = tempfile::tempdir().unwrap();
        let log = Log::new(t.path());
        let mut seq = 0;
        let entries = json!([{"event":"ok","seq":1,"fields":{"text":"secret","reason":"https://secret","count":3,"request_id":"secret","level":"ERROR","rejection_reason":"secret","image_bytes":"secret"}}]);
        log.page(&entries, &"a".repeat(32), &mut seq);
        log.page(&entries, "", &mut seq);
        drop(log);
        let file = fs::read_to_string(t.path().join("logs").join(LOG)).unwrap();
        assert_eq!(file.lines().count(), 1);
        assert!(!file.contains("secret"));
        assert!(file.contains("page.ok"));
        let v: Value = serde_json::from_str(&file).unwrap();
        assert_eq!(v["count"], 3);
        assert_eq!(v["level"], "INFO");
    }
    #[test]
    fn rotations_and_legacy() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(OLD), "legacy").unwrap();
        import_old(dir.path());
        for n in 0..8 {
            fs::write(dir.path().join(LOG), n.to_string()).unwrap();
            rotate(dir.path()).unwrap();
        }
        assert_eq!(
            fs::read_to_string(dir.path().join(filename(LOG, 5))).unwrap(),
            "3"
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 6);
    }
    #[test]
    fn native_sampling() {
        let v = Resources::default().snapshot(0);
        assert!(v["process_memory_bytes"].as_u64().unwrap() > 0);
        assert!(v["system_memory_total_bytes"].as_u64().unwrap() > 0);
    }
    #[test]
    fn write_recovery_and_dropped_events_are_distinct() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("logs");
        fs::write(&dir, "blocked").unwrap();
        let lost = AtomicU64::new(7);
        let events = (0..2).map(|i| {
            if i == 1 {
                fs::remove_file(&dir).unwrap();
            }
            json!({"event":"app.test","request_id":"private","session_id":"same","count":i})
        });
        write_records(&dir, events, &lost);
        let file = fs::read_to_string(dir.join(LOG)).unwrap();
        let rows: Vec<Value> = file
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["count"], 1);
        assert_eq!(rows[1]["event"], "diagnostics.write_recovered");
        assert_eq!(rows[1]["write_failures"], 1);
        assert_eq!(rows[2]["event"], "diagnostics.queue_dropped");
        assert_eq!(rows[2]["dropped_count"], 7);
        for r in &rows[1..] {
            assert_eq!(r["session_id"], "same");
            assert!(r.get("request_id").is_none());
        }
        assert_eq!(lost.load(Ordering::Relaxed), 0);
    }
    #[test]
    fn saturated_queue_never_waits_for_a_reader() {
        let (tx, rx) = sync_channel(1);
        let log = Log {
            session: config::id(),
            start: Instant::now(),
            tx: Some(tx),
            handle: None,
            lost: Arc::default(),
        };
        for i in 0..5 {
            log.event("event", "", json!({"count":i}));
        }
        assert_eq!(log.lost.load(Ordering::Relaxed), 4);
        assert_eq!(rx.try_recv().unwrap()["count"], 0);
    }
    #[test]
    fn renderer_sampling_is_reset_after_process_reuse() {
        let mut r = Resources::default();
        let pid = std::process::id();
        let first = r.snapshot(pid);
        assert!(first["renderer_memory_bytes"].as_u64().unwrap() > 0);
        assert!(first.get("renderer_cpu_percent").is_none());
        assert!(r.snapshot(pid)["renderer_cpu_percent"]
            .as_f64()
            .unwrap()
            .is_finite());
        r.previous[1].as_mut().unwrap().1 = 0;
        assert!(r.snapshot(pid).get("renderer_cpu_percent").is_none());
        assert!(
            r.snapshot(u32::MAX)["process_memory_bytes"]
                .as_u64()
                .unwrap()
                > 0
        );
    }
}
