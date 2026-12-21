use crate::config::{self, Settings};
use anyhow::{bail, ensure, Context, Result};
use libloading::Library;
use serde_json::{json, Value};
mod package;
pub use package::{launch, package_evidence, BUNDLED};
use std::ffi::{c_char, CStr, CString};
use std::fs::{self, File};

use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use windows_sys::Win32::System::LibraryLoader::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
pub fn error_dialog(text: &str) {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(text).as_ptr(),
            wide("GPTTranslator").as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}
pub struct Runtime {
    pub path: PathBuf,
    _files: Vec<File>,
}
impl Runtime {
    pub fn prepare() -> Result<Self> {
        let (path, files) = package::open()?;
        Ok(Self {
            path,
            _files: files,
        })
    }
    pub fn configure(&self) -> Result<()> {
        for (k, v) in [
            ("QT_PLUGIN_PATH", "plugins"),
            ("QT_QPA_PLATFORM_PLUGIN_PATH", "plugins/platforms"),
            ("QTWEBENGINEPROCESS_PATH", "QtWebEngineProcess.exe"),
            ("QTWEBENGINE_RESOURCES_PATH", "resources"),
            (
                "QTWEBENGINE_LOCALES_PATH",
                "translations/qtwebengine_locales",
            ),
            ("ORT_DYLIB_PATH", "onnxruntime.dll"),
        ] {
            std::env::set_var(k, self.path.join(v));
        }
        let dir = wide(&self.path.to_string_lossy());
        unsafe {
            ensure!(
                SetDefaultDllDirectories(
                    LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS
                ) != 0,
                "A DLL-keresés nem állítható be."
            );
            ensure!(
                !AddDllDirectory(dir.as_ptr()).is_null(),
                "A futtatókörnyezet nem állítható be."
            );
        }
        Ok(())
    }
}

type Call = unsafe extern "C" fn(*const c_char, *const c_char) -> *const c_char;
pub struct Qt {
    invoke: Call,
    _library: std::mem::ManuallyDrop<Library>,
    _gui_thread: PhantomData<Rc<()>>,
}
impl Qt {
    pub fn load(runtime: &Runtime) -> Result<Self> {
        runtime.configure()?;
        // Az ABI a saját, ellenőrzött csomagunkból jön. A könyvtár a függvénymutatónál tovább él.
        unsafe {
            let lib = Library::new(runtime.path.join("gptqt.dll"))
                .context("A Qt futtatókörnyezet nem tölthető be.")?;
            let invoke = *lib.get::<Call>(b"qt_call\0")?;
            Ok(Self {
                invoke,
                _library: std::mem::ManuallyDrop::new(lib),
                _gui_thread: PhantomData,
            })
        }
    }
    pub fn call(&self, op: &str, data: Value) -> Value {
        let name = CString::new(op).unwrap();
        let args = CString::new(data.to_string()).unwrap();
        // A hívás szinkron, az eredmény a következő hívásig a Qt tulajdona.
        let raw = unsafe { CStr::from_ptr((self.invoke)(name.as_ptr(), args.as_ptr())) };
        let result: Value =
            serde_json::from_slice(raw.to_bytes()).expect("A Qt válasza érvénytelen.");
        assert_ne!(result["failure"], true, "A Qt-hívás sikertelen: {op}");
        result
    }
    pub fn info(&self) -> Value {
        self.call("info", json!({}))
    }
    pub fn flag(&self, op: &str, value: bool) {
        self.call(op, json!({"value":value}));
    }
    pub fn step(&self, ms: u32) -> Vec<Value> {
        let mut answer = self.call("step", json!({"ms":ms}));
        std::mem::take(answer["events"].as_array_mut().unwrap())
    }
    pub fn app(&self, rt: &Runtime, s: &Settings, offline: bool, headless: bool) -> Result<()> {
        let flags = if offline {
            s.chromium_flags("--use-fake-device-for-media-stream --disable-background-networking")
        } else {
            s.chromium_flags(&std::env::var("QTWEBENGINE_CHROMIUM_FLAGS").unwrap_or_default())
        };
        let offscreen = offline || headless;
        // A Windows rendszerben a Qt DLL és a statikusan linkelt Rust futtatókörnyezet
        // külön környezeti változókat is láthat. Az induló Qt is igazolja a beállítást.
        let ready = self.call(
            "app",
            json!({"plugins":rt.path.join("plugins"),"offscreen":offscreen,"flags":flags}),
        );
        ensure!(
            ready["flagsApplied"] == true && (!offscreen || ready["platform"] == "offscreen"),
            "A Qt indítási beállításait nem sikerült érvényesíteni."
        );
        Ok(())
    }
    fn lock(&self, path: &Path) -> bool {
        self.call("lock", json!({"name":path}))["ok"] == true
    }
    pub fn prepare_profile(&self, root: &Path, old: &[PathBuf]) -> Result<bool> {
        config::ordinary(root)?;
        let parent = root.parent().context("Érvénytelen adatmappa.")?;
        fs::create_dir_all(parent)?;
        let migration = parent.join(format!(
            ".{}.migration.lock",
            root.file_name().unwrap().to_string_lossy()
        ));
        ensure!(
            self.lock(&migration),
            "A GPTTranslator profiljának átvétele már folyamatban van."
        );
        let instance = root.join("instance.lock");
        if instance.exists() {
            if !self.lock(&instance) {
                self.call("unlock", json!({"name":migration}));
                return Ok(false);
            }
            self.call("unlock", json!({"name":instance}));
        }
        let mut sources = vec![];
        for src in old {
            if config::ordinary(src)? {
                ensure!(src.is_dir() && self.lock(&src.join("instance.lock")),
                    "A korábbi alkalmazás még fut vagy használja a profilt. Zárd be teljesen a tálcaikonjánál is.");
                sources.push(src.clone());
            }
        }
        config::migrate(root, &sources)?;
        fs::create_dir_all(root)?;
        let primary = self.lock(&instance);
        self.call("unlock", json!({"name":migration}));
        Ok(primary)
    }
    pub fn instance(&self, root: &Path, primary: bool) -> Result<()> {
        let hash = config::hash(config::path_key(&root.canonicalize()?).as_bytes());
        let name = format!("GPTTranslatorDesktopSingleton-{}", &hash[..24]);
        if self.call(
            if primary { "listen" } else { "notify" },
            json!({"name":name}),
        )["ok"]
            != true
        {
            bail!("A másik programpéldány még indul, vagy nem válaszol.");
        }
        Ok(())
    }
}
impl Drop for Qt {
    fn drop(&mut self) {
        self.call("shutdown", json!({}));
    }
}

#[derive(Default, Debug)]
pub struct Args {
    pub report: Option<PathBuf>,
    pub seconds: u32,
    pub models: Option<PathBuf>,
    pub staging: bool,
    pub restarted: bool,
    pub preview: Option<PathBuf>,
    pub full: bool,
    pub staging_report: Option<PathBuf>,
}
impl Args {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut cli = Self {
            seconds: 60,
            ..Self::default()
        };
        let mut duration = false;
        let mut it = args.into_iter();
        while let Some(arg) = it.next() {
            let (key, inline) = arg
                .split_once('=')
                .map_or((arg.as_str(), None), |(k, v)| (k, Some(v.to_owned())));
            let mut value = || {
                inline
                    .clone()
                    .or_else(|| it.next())
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .context("Hiányzó argumentum.")
            };
            match key {
                "--self-test-report" => cli.report = Some(value()?.into()),
                "--self-test-model-dir" => cli.models = Some(value()?.into()),
                "--self-test-duration" => {
                    duration = true;
                    cli.seconds = value()?.parse()?;
                }
                "--self-test-preview" => cli.preview = Some(value()?.into()),
                "--self-test-full" if inline.is_none() => cli.full = true,
                "--staging" if inline.is_none() => cli.staging = true,
                "--staging-report" => cli.staging_report = Some(value()?.into()),
                "--nvidia-compat-restarted" if inline.is_none() => cli.restarted = true,
                _ => bail!("Ismeretlen indítási kapcsoló."),
            }
        }
        ensure!(
            (1..=3600).contains(&cli.seconds),
            "Az önteszt ideje 1 és 3600 másodperc közötti lehet."
        );
        ensure!(
            !(cli.staging && cli.report.is_some()),
            "A két tesztmód egyszerre nem használható."
        );
        ensure!(
            cli.report.is_some()
                || (!duration && cli.models.is_none() && cli.preview.is_none() && !cli.full),
            "Az önteszt kapcsolóihoz a --self-test-report megadása szükséges."
        );
        ensure!(
            cli.staging_report.is_none() || cli.staging,
            "Az éles oldal betöltési próbájához a --staging megadása szükséges."
        );
        Ok(cli)
    }
    pub fn isolated(&self) -> bool {
        self.staging || self.report.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cli() {
        let parse = |s: &str| Args::parse(s.split_whitespace().map(str::to_string));
        for s in [
            "--staging --self-test-report x",
            "--self-test-duration 3601",
            "--self-test-duration 0",
            "--unknown",
            "--self-test-model-dir x",
            "--staging=1",
        ] {
            assert!(parse(s).is_err());
        }
        assert!(parse("--self-test-report=x --self-test-duration 1")
            .unwrap()
            .isolated());
        for arg in [
            "--self-test-duration 4",
            "--self-test-full",
            "--self-test-preview x",
            "--self-test-report --staging",
            "--staging-report report.json",
            "--staging --self-test-full",
            "--staging --self-test-model-dir x",
        ] {
            assert!(parse(arg).is_err());
        }
        assert!(parse("--staging --staging-report report.json")
            .unwrap()
            .isolated());
        assert!(!parse("").unwrap().isolated());
    }
}
