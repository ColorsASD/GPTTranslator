use crate::{config::hash, runtime::wide};
use anyhow::{ensure, Context, Result};
use std::ffi::c_void;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinHttp::*;

pub const FILES: [(&str, &str, &str); 3] = [
    (
        "multi_PP-OCRv3_det_mobile.onnx",
        "PP-OCRv4/det",
        "5582933662898cd2b4c2eae8a7e5e4fbdff84773711f29db00a1cbd185059001",
    ),
    (
        "ch_ppocr_mobile_v2.0_cls_mobile.onnx",
        "PP-OCRv4/cls",
        "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c",
    ),
    (
        "latin_PP-OCRv5_rec_mobile.onnx",
        "PP-OCRv5/rec",
        "b20bd37c168a570f583afbc8cd7925603890efbcdc000a59e22c269d160b5f5a",
    ),
];
const MAX_BYTES: u64 = 32 * 1024 * 1024;
struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
fn handle(raw: *mut c_void) -> Result<Handle> {
    ensure!(!raw.is_null(), "Az OCR-modell letöltése nem indítható el.");
    Ok(Handle(raw))
}
fn download(path: &str, stop: &AtomicBool) -> Result<Vec<u8>> {
    let started = Instant::now();
    // A kérés kizárólag rögzített modellútvonalat használ, kép vagy más felhasználói adat nélkül.
    unsafe {
        let session = handle(WinHttpOpen(
            wide(&format!("GPTTranslator/{}", crate::config::VERSION)).as_ptr(),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        ensure!(WinHttpSetTimeouts(session.0, 10000, 15000, 15000, 30000) != 0);
        let host = handle(WinHttpConnect(
            session.0,
            wide("www.modelscope.cn").as_ptr(),
            443,
            0,
        ))?;
        let req = handle(WinHttpOpenRequest(
            host.0,
            wide("GET").as_ptr(),
            wide(path).as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
        ensure!(
            WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) != 0,
            "Az OCR-modell letöltése nem sikerült."
        );
        ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
        ensure!(
            WinHttpReceiveResponse(req.0, null_mut()) != 0,
            "Az OCR-modell letöltése nem sikerült."
        );
        let mut status = 0u32;
        let mut size = 4;
        ensure!(
            WinHttpQueryHeaders(
                req.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut status as *mut u32).cast(),
                &mut size,
                null_mut()
            ) != 0
                && status == 200,
            "Az OCR-modell nem érhető el."
        );
        let mut out = vec![];
        let mut chunk = vec![0u8; 65536];
        loop {
            ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
            ensure!(
                started.elapsed() < Duration::from_secs(120),
                "Az OCR-modell letöltése nem fejeződött be időben."
            );
            let mut n = 0;
            ensure!(
                WinHttpReadData(req.0, chunk.as_mut_ptr().cast(), chunk.len() as u32, &mut n) != 0
            );
            if n == 0 {
                break;
            }
            ensure!(out.len() + n as usize <= MAX_BYTES as usize);
            out.extend_from_slice(&chunk[..n as usize]);
        }
        Ok(out)
    }
}
pub fn read(dir: &Path, index: usize, online: bool) -> Result<Vec<u8>> {
    read_cancellable(dir, index, online, &AtomicBool::new(false), &|_, _| {})
}
pub type Progress<'a> = dyn Fn(&'static str, usize) + 'a;
/// Pontosan az ellenőrzött bájtokat kapja az ONNX Runtime. A fájlt nem nyitjuk meg újra.
pub fn read_cancellable(
    dir: &Path,
    index: usize,
    online: bool,
    stop: &AtomicBool,
    progress: &Progress<'_>,
) -> Result<Vec<u8>> {
    ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
    let update = |event| progress(event, index + 1);
    update("ocr.model_check_started");
    let (name, folder, digest) = FILES[index];
    let path = dir.join(name);
    if path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
    {
        let data = fs::read(&path).inspect_err(|_| update("ocr.model_check_failed"))?;
        if hash(&data) == digest {
            update("ocr.model_check_completed");
            return Ok(data);
        }
    }
    if !online {
        update("ocr.model_check_failed");
    }
    ensure!(
        online,
        "Hiányzó vagy hibás ellenőrzőösszegű OCR-modell: {name}"
    );
    update("ocr.model_download_started");
    let bytes = download(
        &format!("/models/RapidAI/RapidOCR/resolve/v3.9.2/onnx/{folder}/{name}"),
        stop,
    )
    .inspect_err(|_| update("ocr.model_download_failed"))?;
    ensure!(!stop.load(Ordering::Relaxed), "Az OCR megszakítva.");
    persist_verified(&path, digest, &bytes).inspect_err(|_| update("ocr.model_check_failed"))?;
    update("ocr.model_download_completed");
    Ok(bytes)
}
fn persist_verified(path: &Path, digest: &str, bytes: &[u8]) -> Result<()> {
    ensure!(hash(bytes) == digest, "Eltérő OCR-modell ellenőrzőösszeg.");
    let dir = path.parent().context("Érvénytelen modellútvonal.")?;
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).context("Az OCR-modell nem menthető.")?;
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn download_integrity_precedes_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("minta.onnx");
        std::fs::write(&path, "old").unwrap();
        let digest = super::hash(b"current");
        assert!(super::persist_verified(&path, &digest, b"damaged").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"old");
        super::persist_verified(&path, &digest, b"current").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"current");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }
    #[test]
    fn interrupted_load_preserves_existing_file() {
        let t = tempfile::tempdir().unwrap();
        let path = t.path().join(super::FILES[0].0);
        std::fs::write(&path, "old").unwrap();
        let stop = super::AtomicBool::new(true);
        let err = super::read_cancellable(t.path(), 0, true, &stop, &|_, _| panic!()).unwrap_err();
        assert!(err.to_string().contains("megszakítva"));
        assert_eq!(std::fs::read(path).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(t.path()).unwrap().count(), 1);
    }
    #[test]
    #[ignore = "Hálózati próba. Három nyilvános modell letöltése üres ideiglenes mappába."]
    fn download_and_reopen() {
        let t = tempfile::tempdir().unwrap();
        let mut errors = vec![];
        for (i, (f, _, sha)) in super::FILES.iter().enumerate() {
            let events = std::cell::RefCell::new(Vec::new());
            let report = |e, n| {
                assert_eq!(n, i + 1);
                events.borrow_mut().push(e);
            };
            let stop = super::AtomicBool::new(false);
            match super::read_cancellable(t.path(), i, true, &stop, &report) {
                Ok(bytes) => {
                    assert_eq!(&super::hash(&bytes), sha);
                    assert_eq!(
                        super::read_cancellable(t.path(), i, false, &stop, &report).unwrap(),
                        bytes
                    );
                    assert_eq!(
                        *events.borrow(),
                        [
                            "ocr.model_check_started",
                            "ocr.model_download_started",
                            "ocr.model_download_completed",
                            "ocr.model_check_started",
                            "ocr.model_check_completed"
                        ]
                    );
                    println!("{f} {} {sha}", bytes.len());
                }
                Err(e) => errors.push(format!("{f} {e:#}")),
            }
        }
        assert!(errors.is_empty(), "{errors:?}");
    }
    #[test]
    fn corrupt_model_fails_before_load() {
        let t = tempfile::tempdir().unwrap();
        for (i, (f, _, _)) in super::FILES.iter().enumerate() {
            let p = t.path().join(f);
            assert!(super::read(t.path(), i, false).is_err());
            std::fs::write(&p, "bad").unwrap();
            assert!(super::read(t.path(), i, false).is_err());
            assert_eq!(std::fs::read(p).unwrap(), b"bad");
        }
    }
}
