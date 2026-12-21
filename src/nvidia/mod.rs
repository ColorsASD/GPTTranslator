//! Az alkalmazás saját G-SYNC profiljának kezelése. A mentést új munkamenet igazolja.
mod nvapi;
use crate::config::{atomic_write, hash, now, ordinary, path_key};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use uuid::Uuid;

const VRR: u32 = 0x10A879CF;
const FORCE_OFF: u32 = 1;
const CREATOR: &str = "gpttranslator.nvidia_compat/v1";
const LEGACY: &str = "gamer_translator.nvidia_compat/v1";
const BRAND: &str = "GPTTranslator";
const OLD_BRAND: &str = "Gamer Translator";
#[derive(Clone, Debug)]
struct Profile {
    handle: usize,
    name: String,
    force_off: bool,
    // Csak az egyetlen, érintetlen helyi beállítást és egyetlen EXE-t tartalmazó profilnál van érték.
    exclusive: Option<(String, String)>,
}
trait Session {
    fn application(&mut self, exe: &str) -> Result<Option<Profile>>;
    fn profile(&mut self, name: &str) -> Result<Option<Profile>>;
    fn create(&mut self, name: &str, exe: &str) -> Result<()>;
    fn delete(&mut self, profile: &Profile) -> Result<()>;
    fn save(&mut self) -> Result<()>;
}
#[derive(Debug)]
struct Status {
    state: &'static str,
    changed: bool,
    verified: bool,
    code: i32,
}
impl Status {
    fn new(state: &'static str, changed: bool) -> Self {
        Self {
            state,
            changed,
            verified: state != "ownership_unproven",
            code: 0,
        }
    }
    fn error(error: anyhow::Error) -> Self {
        let code = nvapi::error_code(&error);
        Self {
            state: if matches!(code, -2 | -3 | -6 | -104) {
                "unsupported"
            } else {
                "failed"
            },
            code,
            verified: false,
            changed: false,
        }
    }
}
fn suffix(path: &str) -> String {
    hash(path_key(Path::new(path)).as_bytes())[..16].to_string()
}
fn name(brand: &str, key: &str) -> String {
    format!("ColorsASD {brand} - auto {key}")
}
fn read(path: &Path) -> Value {
    fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .filter(Value::is_object)
        .unwrap_or(Value::Null)
}
fn same(left: &str, right: &str) -> bool {
    path_key(Path::new(left)) == path_key(Path::new(right))
}
fn valid_uuid(id: &Value) -> bool {
    id.as_str().is_some_and(|s| Uuid::parse_str(s).is_ok())
}
fn recorded(doc: &Value, exe: &str, brand: &str) -> bool {
    doc["schema"] == 1
        && doc["created_by"] == if brand == BRAND { CREATOR } else { LEGACY }
        && valid_uuid(&doc["transaction_uuid"])
        && doc["application"].as_str().is_some_and(|s| same(s, exe))
        && doc["profile_name"] == name(brand, &suffix(exe))
        && doc["setting_id"] == VRR
        && doc["setting_value"] == FORCE_OFF
        && doc["created_profile_owned"] == true
        && doc["baseline"] == json!({"application_absent":true,"profile_absent":true})
}
fn owned(p: &Profile, doc: &Value, exe: &str, brand: &str) -> bool {
    p.handle != 0
        && recorded(doc, exe, brand)
        && p.name == doc["profile_name"]
        && p.force_off
        && p.exclusive
            .as_ref()
            .is_some_and(|(path, friendly)| same(path, exe) && friendly == brand)
}
fn bound(
    app: &Option<Profile>,
    profile: &Option<Profile>,
    state: &Value,
    exe: &str,
    brand: &str,
) -> bool {
    matches!((app,profile),(Some(a),Some(p)) if a.handle==p.handle&&owned(p,state,exe,brand)&&owned(a,state,exe,brand))
}
fn verify_save(save: Result<()>, verified: bool, doc: &mut Value) -> Result<i32> {
    if !verified {
        save?;
        anyhow::bail!("Az NVIDIA-profil mentése nem igazolható.");
    }
    if let Err(e) = save {
        let code = nvapi::error_code(&e);
        doc["recovered_save_error"] = json!(code);
        return Ok(code);
    }
    Ok(0)
}
fn migrate<S: Session>(dir: &Path, open: &impl Fn() -> Result<S>, enabled: bool) -> Result<bool> {
    if !ordinary(dir)? {
        return Ok(false);
    }
    let mut changed = false;
    for entry in fs::read_dir(dir)? {
        let file = entry?.path();
        if file.extension().is_none_or(|x| x != "json") || !ordinary(&file)? {
            continue;
        }
        let mut state = read(&file);
        let Some(exe) = state["application"].as_str().map(str::to_string) else {
            continue;
        };
        if !Path::new(&exe).is_absolute() || !recorded(&state, &exe, OLD_BRAND) {
            continue;
        }
        let key = suffix(&exe);
        if file.file_stem().unwrap_or_default() != key.as_str() {
            continue;
        }
        let source = name(OLD_BRAND, &key);
        let target = name(BRAND, &key);
        let intent = &state["brand_migration"];
        let pending = intent["target_absent"] == true
            && intent["target_profile_name"] == target
            && valid_uuid(&intent["transaction_uuid"]);
        let mut derived = state.clone();
        derived.as_object_mut().unwrap().remove("brand_migration");
        derived["profile_name"] = json!(target);
        derived["created_by"] = json!(CREATOR);
        derived["migrated_from_profile_name"] = json!(source);
        derived["migrated_from_transaction_uuid"] = state["transaction_uuid"].clone();
        derived["stage"] = json!("applied");
        derived["transaction_uuid"] = if pending {
            intent["transaction_uuid"].clone()
        } else {
            json!(Uuid::new_v4().to_string())
        };
        let mut session = open()?;
        let app = session.application(&exe)?;
        let legacy = session.profile(&source)?;
        let current = session.profile(&target)?;
        if legacy.is_none() {
            if pending && bound(&app, &current, &derived, &exe, BRAND) {
                atomic_write(&file, &derived, false)?;
                changed = true;
            }
            continue;
        }
        if current.is_some() || !bound(&app, &legacy, &state, &exe, OLD_BRAND) {
            continue;
        }
        if enabled {
            state["brand_migration"] = json!({"target_profile_name":target,"target_absent":true,"transaction_uuid":derived["transaction_uuid"]});
        } else {
            state["stage"] = json!("restore_pending");
        }
        atomic_write(&file, &state, false)?;
        session.delete(legacy.as_ref().unwrap())?;
        if enabled {
            session.create(&target, &exe)?;
        }
        let saved = session.save();
        drop(session);
        let mut check = open()?;
        let after = check.application(&exe)?;
        let current = check.profile(&target)?;
        let ok = check.profile(&source)?.is_none()
            && if enabled {
                bound(&after, &current, &derived, &exe, BRAND)
            } else {
                after.is_none() && current.is_none()
            };
        if !enabled {
            derived = state;
            derived["stage"] = json!("restored");
        }
        verify_save(saved, ok, &mut derived)?;
        atomic_write(&file, &derived, false)?;
        changed = true;
    }
    Ok(changed)
}
fn configure<S: Session>(
    dir: &Path,
    exe: &str,
    enabled: bool,
    open: impl Fn() -> Result<S>,
) -> Result<Status> {
    let file = Path::new(exe);
    ensure!(
        file.is_absolute()
            && file
                .extension()
                .is_some_and(|v| v.eq_ignore_ascii_case("exe")),
        "Érvénytelen alkalmazásútvonal."
    );
    let changed = migrate(dir, &open, enabled)?;
    let key = suffix(exe);
    let name = name(BRAND, &key);
    let path = dir.join(format!("{key}.json"));
    ordinary(&path)?;
    let mut state = read(&path);
    let mut session = open()?;
    let app = session.application(exe)?;
    let profile = session.profile(&name)?;
    if enabled {
        if let Some(existing) = &app {
            let ours = bound(&app, &profile, &state, exe, BRAND);
            let status = if existing.name == name && !ours {
                "ownership_unproven"
            } else if ours {
                "already_applied"
            } else if existing.force_off {
                "already_configured"
            } else {
                "existing_profile"
            };
            if ours && state["stage"] == "save_pending" {
                state["stage"] = json!("applied");
                atomic_write(&path, &state, false)?;
            }
            return Ok(Status::new(status, changed));
        }
        if profile.is_some() {
            return Ok(Status::new("ownership_unproven", changed));
        }
        let transaction = Uuid::new_v4().to_string();
        state = json!({"schema":1,"created_by":CREATOR,"transaction_uuid":transaction,"application":exe,"profile_name":name,
            "setting_id":VRR,"setting_value":FORCE_OFF,"baseline":{"application_absent":true,"profile_absent":true},
            "created_profile_owned":false,"stage":"prepared","created_at":now()});
        let backups = dir.join("backups");
        ordinary(&backups)?;
        atomic_write(
            &backups.join(format!("{key}-{transaction}.json")),
            &state,
            true,
        )?;
        atomic_write(&path, &state, false)?;
        session.create(&name, exe)?;
        state["created_profile_owned"] = json!(true);
        state["stage"] = json!("save_pending");
    } else {
        let Some(p) = &profile else {
            if app.is_none() && recorded(&state, exe, BRAND) && state["stage"] == "restore_pending"
            {
                state["stage"] = json!("restored");
                atomic_write(&path, &state, false)?;
            }
            return Ok(Status::new("disabled", changed));
        };
        if !bound(&app, &profile, &state, exe, BRAND) {
            return Ok(Status::new("ownership_unproven", changed));
        }
        state["stage"] = json!("restore_pending");
        atomic_write(&path, &state, false)?;
        session.delete(p)?;
    }
    if enabled {
        atomic_write(&path, &state, false)?;
    }
    let saved = session.save();
    drop(session);
    let mut check = open()?;
    let app = check.application(exe)?;
    let profile = check.profile(&name)?;
    let verified = if enabled {
        bound(&app, &profile, &state, exe, BRAND)
    } else {
        app.is_none() && profile.is_none()
    };
    let code = verify_save(saved, verified, &mut state)?;
    let stage = if enabled { "applied" } else { "restored" };
    state["stage"] = json!(stage);
    atomic_write(&path, &state, false)?;
    Ok(Status {
        code,
        ..Status::new(stage, true)
    })
}
pub fn apply(root: &Path, enabled: bool, log: &crate::log::Log) -> bool {
    if !crate::runtime::BUNDLED || !cfg!(target_arch = "x86_64") {
        return false;
    }
    let status = (|| {
        let exe = std::env::current_exe()?.canonicalize()?;
        let path = crate::config::windows_path(&exe);
        configure(
            &root.join("nvidia-compat"),
            &path,
            enabled,
            nvapi::Driver::open,
        )
    })()
    .unwrap_or_else(Status::error);
    log.event(
        "nvidia.compatibility_configured",
        "",
        json!({"state":status.state,"code":status.code,
        "changed":status.changed,"verified":status.verified,"nvidia_fix_enabled":enabled}),
    );
    status.changed && status.verified
}
#[cfg(test)]
mod tests;
