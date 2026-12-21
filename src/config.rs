use anyhow::{bail, ensure, Context, Result};
use chrono::{SecondsFormat, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use tempfile::{Builder, NamedTempFile};

pub const HOME: &str = "https://chatgpt.com/";
pub const VERSION: &str = concat!(
    env!("CARGO_PKG_VERSION_MAJOR"),
    ".",
    env!("CARGO_PKG_VERSION_MINOR")
);

pub fn hash(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}
pub fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
pub fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, false)
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub monitoring_enabled: bool,
    pub chatgpt_url: String,
    #[serde(rename = "keepChatGptInBackground")]
    pub keep_chatgpt_in_background: bool,
    pub game_mode_enabled: bool,
    pub prompt_template: String,
    pub auto_submit: bool,
    pub copy_response_to_clipboard: bool,
    pub ocr_text_from_clipboard_image: bool,
    #[serde(rename = "webViewGpuAccelerationEnabled")]
    pub webview_gpu_acceleration_enabled: bool,
    pub nvidia_mouse_lag_fix_enabled: bool,
    pub type_out_hotkey_enabled: bool,
    pub type_out_hotkey: String,
    pub screen_clip_hotkey_enabled: bool,
    pub screen_clip_hotkey: String,
    pub quick_chat_hotkey_enabled: bool,
    pub quick_chat_hotkey: String,
    pub overlay_opacity_percent: u32,
    pub overlay_duration_seconds: u32,
    pub page_ready_timeout_ms: u32,
}
impl Default for Settings {
    fn default() -> Self {
        serde_json::from_str(include_str!("../assets/defaults.json")).unwrap()
    }
}
impl Settings {
    pub fn from_value(raw: &Value) -> Self {
        let mut doc: Value = serde_json::from_str(include_str!("../assets/defaults.json")).unwrap();
        for (k, v) in doc.as_object_mut().unwrap() {
            let item = &raw[k];
            match v {
                Value::Bool(b) => match item {
                    Value::Bool(x) => *b = *x,
                    Value::String(s) => {
                        if let Ok(x) = s.trim().to_ascii_lowercase().parse() {
                            *b = x
                        }
                    }
                    _ => {}
                },
                Value::Number(_) => {
                    let (lo, hi) = match k.as_str() {
                        "overlayOpacityPercent" => (1, 100),
                        "overlayDurationSeconds" => (1, 120),
                        _ => (1000, 120000),
                    };
                    if let Some(x) = item
                        .as_f64()
                        .map(|n| n as i64)
                        .or_else(|| item.as_str()?.trim().parse().ok())
                    {
                        *v = json!(x.clamp(lo, hi));
                    }
                }
                Value::String(s) => {
                    if let Some(x) = item.as_str().filter(|x| !x.is_empty()) {
                        *s = x.to_string()
                    }
                }
                _ => {}
            }
        }
        let mut out: Self = serde_json::from_value(doc).unwrap();
        out.auto_submit = true;
        if out.type_out_hotkey == "F6"
            || (raw.get("screenClipHotkey").is_none() && out.type_out_hotkey == "Ctrl+Alt+Shift+V")
        {
            out.type_out_hotkey = "Alt+V".into();
        }
        if out.screen_clip_hotkey == "F5" {
            out.screen_clip_hotkey = "Alt+C".into();
        }
        let old: Vec<String> =
            serde_json::from_str(include_str!("../assets/legacy-prompts.json")).unwrap();
        if old.contains(&hash(out.prompt_template.as_bytes())) {
            out.prompt_template = Self::default().prompt_template;
        }
        out
    }
    pub fn isolated(offline: bool) -> Self {
        Self {
            monitoring_enabled: offline,
            type_out_hotkey_enabled: false,
            screen_clip_hotkey_enabled: false,
            quick_chat_hotkey_enabled: false,
            webview_gpu_acceleration_enabled: false,
            ocr_text_from_clipboard_image: false,
            page_ready_timeout_ms: 5000,
            ..Self::default()
        }
    }
    pub fn restart_for(&self, next: &Self) -> bool {
        self.webview_gpu_acceleration_enabled != next.webview_gpu_acceleration_enabled
            || self.nvidia_mouse_lag_fix_enabled != next.nvidia_mouse_lag_fix_enabled
    }
    pub fn chromium_flags(&self, existing: &str) -> String {
        let gpu = ["--enable-gpu-rasterization", "--enable-zero-copy"];
        let bg = [
            "--disable-background-timer-throttling",
            "--disable-backgrounding-occluded-windows",
            "--disable-renderer-backgrounding",
        ];
        let off = ["--disable-gpu", "--disable-gpu-compositing"];
        let mut flags = Vec::new();
        let mut features = BTreeSet::new();
        for s in existing.split_whitespace() {
            if let Some(list) = s.strip_prefix("--disable-features=") {
                features.extend(list.split(',').map(str::trim).filter(|x| !x.is_empty()));
            } else if !(gpu.contains(&s)
                || bg.contains(&s)
                || off.contains(&s)
                || flags.contains(&s))
            {
                flags.push(s);
            }
        }
        features.remove("CalculateNativeWinOcclusion");
        if self.webview_gpu_acceleration_enabled {
            flags.extend(gpu);
            if self.keep_chatgpt_in_background {
                flags.extend(bg);
                features.insert("CalculateNativeWinOcclusion");
            }
        } else {
            flags.extend(off);
        }
        let feature_arg = format!(
            "--disable-features={}",
            features.iter().copied().collect::<Vec<_>>().join(",")
        );
        if !features.is_empty() {
            flags.push(&feature_arg);
        }
        flags.join(" ")
    }
}
pub fn atomic_write(path: &Path, data: &Value, exclusive: bool) -> Result<()> {
    let dir = path.parent().context("Hiányzó célkönyvtár.")?;
    fs::create_dir_all(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, data)?;
    file.flush()?;
    file.as_file().sync_all()?;
    if exclusive {
        file.persist_noclobber(path)?;
    } else {
        file.persist(path)?;
    }
    Ok(())
}

pub struct Store {
    pub root: PathBuf,
    doc: Value,
    pub recovered: bool,
}
impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root.join("browser"))?;
        let path = root.join("settings.json");
        let mut recovered = false;
        let doc = match fs::read(&path) {
            Ok(data) => match serde_json::from_slice::<Value>(&data) {
                Ok(val) if val.is_object() => val,
                _ => {
                    fs::copy(&path, root.join(format!("settings-{}.invalid", id())))?;
                    recovered = true;
                    json!({})
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            root: root.to_owned(),
            doc,
            recovered,
        })
    }
    pub fn settings(&self) -> Settings {
        Settings::from_value(&self.doc["settings"])
    }
    pub fn text(&self) -> &str {
        self.doc["lastTranslatedText"].as_str().unwrap_or("")
    }
    pub fn status(&self) -> String {
        let v = &self.doc["lastRunStatus"];
        let msg = v["message"].as_str().unwrap_or("");
        if msg.is_empty() {
            return "Még nincs futási állapot.".into();
        }
        let time = v["at"]
            .as_str()
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%Y. %m. %d. %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default();
        format!("{time} – {msg}")
    }
    pub fn set(&mut self, key: &str, v: Value) -> Result<()> {
        if self.doc[key] == v {
            return Ok(());
        }
        let mut next = self.doc.clone();
        next[key] = v;
        atomic_write(&self.root.join("settings.json"), &next, false)?;
        self.doc = next;
        Ok(())
    }
    pub fn set_status(&mut self, message: &str) -> Result<()> {
        self.set("lastRunStatus", json!({"message":message,"at":now()}))
    }
}
pub fn profile_paths() -> Result<(PathBuf, Vec<PathBuf>)> {
    let home =
        PathBuf::from(std::env::var_os("USERPROFILE").context("Hiányzó felhasználói könyvtár.")?);
    let mut legacy = vec![];
    let root = match std::env::var_os("LOCALAPPDATA").filter(|s| !s.is_empty()) {
        Some(dir) => {
            let p = PathBuf::from(dir);
            legacy.push(p.join("Gamer Translator"));
            p.join("GPTTranslator")
        }
        None => home.join(".gpttranslator"),
    };
    legacy.push(home.join(".gamer-translator"));
    Ok((root, legacy))
}
pub fn ordinary(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                meta.file_attributes() & 0x400 == 0,
                "Az adatmappa hivatkozást tartalmaz. Az átvétel leállt."
            );
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn copy_tree(from: &Path, to: &Path, top: bool) -> Result<()> {
    for item in fs::read_dir(from)? {
        let item = item?;
        let name = item.file_name();
        let src = item.path();
        ensure!(ordinary(&src)?, "Az átvétel közben megváltozott a profil.");
        if top && name.eq_ignore_ascii_case("instance.lock") {
            continue;
        }
        let dst = to.join(name);
        if src.is_dir() {
            fs::create_dir(&dst)?;
            copy_tree(&src, &dst, false)?;
        } else {
            fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}
/// A hívó a teljes másolás alatt birtokolja a régi profilok és a migráció zárját.
pub fn migrate(target: &Path, sources: &[PathBuf]) -> Result<bool> {
    let exists = ordinary(target)?;
    let Some(source) = sources.first() else {
        return Ok(false);
    };
    ensure!(
        ordinary(source)? && source.is_dir(),
        "Érvénytelen régi adatmappa."
    );
    if exists && fs::read_dir(target)?.next().is_some() {
        if target.join("settings.json").is_file() || target.join("browser/storage").is_dir() {
            return Ok(false);
        }
        bail!("Az új adatmappában már vannak fájlok, de a profil átvétele nem igazolható.");
    }
    let dir = target.parent().context("Érvénytelen adatmappa.")?;
    let src = source.canonicalize()?;
    let dst = dir.canonicalize()?.join(target.file_name().unwrap());
    ensure!(
        !src.starts_with(&dst) && !dst.starts_with(&src),
        "Egymásba ágyazott profilok."
    );
    let stage = Builder::new()
        .prefix(".GPTTranslator-migration-")
        .tempdir_in(dir)?;
    copy_tree(source, stage.path(), true)?;
    if exists {
        fs::remove_dir(target)?;
    }
    fs::rename(stage.path(), target)?;
    Ok(true)
}
pub fn windows_path(p: &Path) -> String {
    let path = p.to_string_lossy().replace('/', r"\");
    if path
        .get(..8)
        .is_some_and(|s| s.eq_ignore_ascii_case(r"\\?\UNC\"))
    {
        return format!(r"\\{}", &path[8..]);
    }
    path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
}
pub fn path_key(p: &Path) -> String {
    windows_path(p).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn default_schema() {
        let d = Settings::default();
        assert_eq!(
            json!(d),
            serde_json::from_str::<Value>(include_str!("../assets/defaults.json")).unwrap()
        );
        assert_eq!(Settings::from_value(&json!(null)), d);
        assert!(d.ocr_text_from_clipboard_image && d.webview_gpu_acceleration_enabled);
    }
    #[test]
    fn legacy_keys_and_bounds() {
        let data = json!({"autoSubmit":false,"screenClipHotkey":"F5","typeOutHotkey":"F6","overlayOpacityPercent":-1,
            "overlayDurationSeconds":"999","pageReadyTimeoutMs":0,"monitoringEnabled":" false ","gameModeEnabled":"yes"});
        let s = Settings::from_value(&data);
        assert_eq!(
            (s.type_out_hotkey.as_str(), s.screen_clip_hotkey.as_str()),
            ("Alt+V", "Alt+C")
        );
        assert!(!s.monitoring_enabled && s.auto_submit && !s.game_mode_enabled);
        assert_eq!(
            (
                s.overlay_opacity_percent,
                s.overlay_duration_seconds,
                s.page_ready_timeout_ms
            ),
            (1, 120, 1000)
        );
    }
    #[test]
    fn restart_only_on_driver_or_acceleration_change() {
        let original = Settings::default();
        let doc = json!(original);
        for (key, value) in doc.as_object().unwrap() {
            let mut altered = doc.clone();
            altered[key] = match value {
                Value::Bool(v) => json!(!v),
                Value::String(_) => json!("változtatás"),
                Value::Number(_) => json!(123),
                _ => panic!("Ismeretlen beállítástípus."),
            };
            let other: Settings = serde_json::from_value(altered).unwrap();
            let expected = matches!(
                key.as_str(),
                "webViewGpuAccelerationEnabled" | "nvidiaMouseLagFixEnabled"
            );
            assert_eq!(original.restart_for(&other), expected, "{key}");
            assert_eq!(other.restart_for(&original), expected, "{key}");
            assert!(!other.restart_for(&other));
        }
    }
    #[test]
    fn atomic_persistence() {
        let t = tempfile::tempdir().unwrap();
        let mut s = Store::open(t.path()).unwrap();
        s.set("extra", json!(43)).unwrap();
        s.set("lastTranslatedText", json!("Árvíz 🌿")).unwrap();
        s.set_status("Kész.").unwrap();
        let read = Store::open(t.path()).unwrap();
        assert_eq!(read.text(), "Árvíz 🌿");
        assert_eq!(read.doc["extra"], 43);
        assert!(read.status().contains("Kész."));
        assert!(atomic_write(&t.path().join("settings.json"), &json!({}), true).is_err());
    }
    #[test]
    fn win32_paths_match_legacy_profile_identity() {
        for (verbatim, normal) in [
            (r"\\?\C:\Árvíz\GPTTranslator", r"c:/árvíz/gpttranslator"),
            (
                r"\\?\UNC\Server\Users\Player\GPTTranslator",
                r"\\server\users\player\gpttranslator",
            ),
        ] {
            assert_eq!(path_key(Path::new(verbatim)), path_key(Path::new(normal)));
        }
    }
    #[test]
    fn damaged_settings_are_preserved_before_recovery() {
        for input in [b"[1,2]".as_slice(), b"{", b"false", b"null", b"\xff\x01"] {
            let t = tempfile::tempdir().unwrap();
            let path = t.path().join("settings.json");
            fs::write(&path, input).unwrap();
            let mut store = Store::open(t.path()).unwrap();
            assert!(store.recovered);
            assert_eq!(store.settings(), Settings::default());
            assert_eq!(store.text(), "");
            assert_eq!(fs::read(&path).unwrap(), input);
            store.set("lastTranslatedText", json!("szöveg")).unwrap();
            let saved = fs::read_dir(t.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .find(|p| p.extension().is_some_and(|ext| ext == "invalid"))
                .unwrap();
            assert_eq!(fs::read(saved).unwrap(), input);
            let reopened = Store::open(t.path()).unwrap();
            assert!(!reopened.recovered);
            assert_eq!(reopened.text(), "szöveg");
        }
    }
    #[test]
    fn locked_store_does_not_change_cache_or_leave_temp_files() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let mut store = Store::open(t.path()).unwrap();
        store.set("lastTranslatedText", json!("előző")).unwrap();
        let path = t.path().join("settings.json");
        let saved = fs::read(&path).unwrap();
        let handle = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&path)
            .unwrap();
        store.set("lastTranslatedText", json!("előző")).unwrap();
        assert!(store.set("lastTranslatedText", json!("új")).is_err());
        assert_eq!(store.text(), "előző");
        assert_eq!(fs::read(&path).unwrap(), saved);
        assert_eq!(fs::read_dir(t.path()).unwrap().count(), 2);
        drop(handle);
        store.set("lastTranslatedText", json!("új")).unwrap();
        assert_eq!(Store::open(t.path()).unwrap().text(), "új");
    }
    #[test]
    fn profile_copy_never_merges() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("old");
        let dst = t.path().join("new");
        fs::create_dir_all(src.join("browser/storage")).unwrap();
        fs::write(src.join("browser/storage/test"), "a").unwrap();
        fs::write(src.join("instance.lock"), "lock").unwrap();
        assert!(migrate(&dst, std::slice::from_ref(&src)).unwrap());
        assert!(!dst.join("instance.lock").exists());
        assert!(src.join("instance.lock").exists());
        fs::write(src.join("browser/storage/test"), "b").unwrap();
        assert!(!migrate(&dst, &[src]).unwrap());
        assert_eq!(fs::read(dst.join("browser/storage/test")).unwrap(), b"a");
    }
    #[test]
    fn flags_preserve_user_features() {
        let mut s = Settings::default();
        let f = s.chromium_flags(
            "--disable-features=Other --disable-gpu --disable-features=Foo,Other --extra",
        );
        assert!(
            f.contains("CalculateNativeWinOcclusion,Foo,Other")
                && f.contains("--extra")
                && !f.contains("--disable-gpu")
        );
        s.webview_gpu_acceleration_enabled = false;
        let f = s.chromium_flags(&f);
        assert!(
            f.contains("--disable-gpu") && !f.contains("background") && !f.contains("Occlusion")
        );
    }
}
