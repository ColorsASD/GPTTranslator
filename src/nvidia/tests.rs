use super::*;
use std::cell::RefCell;
use std::rc::Rc;
const EXE: &str = r"C:\Teszt Képek\GPTTranslator.exe";
const OLD: &str = r"C:\Korábbi\Gamer-Translator.exe";
#[derive(Default)]
struct Database {
    profiles: Vec<(String, Profile)>,
    writes: usize,
    next: usize,
    fail_before: bool,
    fail_after: bool,
    foreign: bool,
}
struct Transaction {
    db: Rc<RefCell<Database>>,
    snapshot: Vec<(String, Profile)>,
}
impl Session for Transaction {
    fn application(&mut self, exe: &str) -> Result<Option<Profile>> {
        Ok(self
            .snapshot
            .iter()
            .find(|(e, _)| same(e, exe))
            .map(|(_, p)| p.clone()))
    }
    fn profile(&mut self, name: &str) -> Result<Option<Profile>> {
        Ok(self
            .snapshot
            .iter()
            .find(|(_, p)| p.name == name)
            .map(|(_, p)| p.clone()))
    }
    fn create(&mut self, name: &str, exe: &str) -> Result<()> {
        let mut d = self.db.borrow_mut();
        d.next += 1;
        self.snapshot.push((
            exe.into(),
            Profile {
                handle: d.next,
                name: name.into(),
                force_off: true,
                exclusive: Some((exe.into(), BRAND.into())),
            },
        ));
        Ok(())
    }
    fn delete(&mut self, p: &Profile) -> Result<()> {
        self.snapshot.retain(|(_, a)| p.handle != a.handle);
        Ok(())
    }
    fn save(&mut self) -> Result<()> {
        let mut d = self.db.borrow_mut();
        d.writes += 1;
        if d.fail_before {
            anyhow::bail!("Mentési hiba.");
        }
        d.profiles = self.snapshot.clone();
        if d.foreign {
            d.profiles[0].1.exclusive = None;
        }
        ensure!(!d.fail_after, "Bizonytalan mentés.");
        Ok(())
    }
}
#[derive(Default)]
struct Fixture {
    db: Rc<RefCell<Database>>,
    dir: Option<tempfile::TempDir>,
}
impl Fixture {
    fn new() -> Self {
        Self {
            dir: Some(tempfile::tempdir().unwrap()),
            ..Self::default()
        }
    }
    fn path(&self) -> &Path {
        self.dir.as_ref().unwrap().path()
    }
    fn file(&self, exe: &str) -> std::path::PathBuf {
        self.path().join(format!("{}.json", suffix(exe)))
    }
    fn check(&self, path: &str, enable: bool) -> Status {
        configure(self.path(), path, enable, || {
            Ok(Transaction {
                db: self.db.clone(),
                snapshot: self.db.borrow().profiles.clone(),
            })
        })
        .unwrap_or_else(Status::error)
    }
    fn run(&self, on: bool) -> Status {
        self.check(EXE, on)
    }
    fn legacy(&self, path: &str) {
        assert_eq!(self.check(path, true).state, "applied");
        let file = self.file(path);
        let mut v = read(&file);
        let old = name(OLD_BRAND, &suffix(path));
        v["created_by"] = json!(LEGACY);
        v["profile_name"] = json!(old);
        atomic_write(&file, &v, false).unwrap();
        let mut db = self.db.borrow_mut();
        let p = &mut db.profiles[0].1;
        p.name = old;
        p.exclusive.as_mut().unwrap().1 = OLD_BRAND.into();
    }
}
#[test]
fn enabled_idempotent_disabled_and_backed_up() {
    let f = Fixture::new();
    assert_eq!(f.run(false).state, "disabled");
    assert_eq!(f.run(true).state, "applied");
    let doc = read(&f.file(EXE));
    assert!(recorded(&doc, EXE, BRAND));
    let backup = fs::read_dir(f.path().join("backups"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let before = read(&backup);
    assert_eq!(before["stage"], "prepared");
    assert_eq!(before["created_profile_owned"], false);
    assert_eq!(f.run(true).state, "already_applied");
    assert_eq!(f.db.borrow().writes, 1);
    assert_eq!(f.run(false).state, "restored");
    assert_eq!(f.run(false).state, "disabled");
    assert_eq!(f.db.borrow().writes, 2);
    assert!(f.db.borrow().profiles.is_empty());
    assert_eq!(read(&backup), before);
}
#[test]
fn different_directories_are_independent() {
    let f = Fixture::new();
    assert_eq!(f.run(true).state, "applied");
    assert_eq!(
        f.check(r"C:\Másik\GPTTranslator.exe", true).state,
        "applied"
    );
    assert_eq!(f.db.borrow().profiles.len(), 2);
    assert_eq!(
        f.check(r"c:\TESZT KÉPEK\gpttranslator.exe", false).state,
        "restored"
    );
    assert_eq!(f.db.borrow().profiles.len(), 1);
}
#[test]
fn never_touch_an_existing_foreign_entry() {
    for force_off in [false, true] {
        let f = Fixture::new();
        f.db.borrow_mut().profiles.push((
            EXE.into(),
            Profile {
                handle: 2,
                name: "Saját".into(),
                force_off,
                exclusive: None,
            },
        ));
        assert_eq!(
            f.run(true).state,
            if force_off {
                "already_configured"
            } else {
                "existing_profile"
            }
        );
        assert_eq!(f.run(false).state, "disabled");
        assert_eq!(f.db.borrow().writes, 0);
    }
}
#[test]
fn journal_is_not_a_blanket_authorization() {
    for key in [
        "schema",
        "transaction_uuid",
        "created_by",
        "profile_name",
        "application",
        "setting_value",
        "setting_id",
        "baseline",
        "created_profile_owned",
    ] {
        let f = Fixture::new();
        f.run(true);
        let mut doc = read(&f.file(EXE));
        doc[key] = json!("ismeretlen");
        atomic_write(&f.file(EXE), &doc, false).unwrap();
        for enabled in [false, true] {
            assert_eq!(f.run(enabled).state, "ownership_unproven", "{key}");
        }
        assert_eq!(f.db.borrow().writes, 1);
    }
    let f = Fixture::new();
    f.run(true);
    fs::write(f.file(EXE), "{hibás").unwrap();
    assert_eq!(f.run(false).state, "ownership_unproven");
    fs::remove_file(f.file(EXE)).unwrap();
    assert_eq!(f.run(true).state, "ownership_unproven");
}
#[test]
fn personal_edits_prevent_changes() {
    for case in 0..4 {
        let f = Fixture::new();
        f.run(true);
        {
            let mut d = f.db.borrow_mut();
            let p = &mut d.profiles[0].1;
            match case {
                0 => p.exclusive = None,
                1 => p.force_off = false,
                2 => p.exclusive.as_mut().unwrap().0 = OLD.into(),
                _ => p.exclusive.as_mut().unwrap().1 = "Módosított".into(),
            }
        }
        for enabled in [false, true] {
            assert_eq!(f.run(enabled).state, "ownership_unproven");
        }
        assert_eq!(f.db.borrow().writes, 1);
    }
}
#[test]
fn backup_failure_prevents_writes() {
    let f = Fixture::new();
    fs::write(f.path().join("backups"), "x").unwrap();
    assert_eq!(f.run(true).state, "failed");
    assert_eq!(f.db.borrow().next, 0);
    assert_eq!(f.db.borrow().writes, 0);
}
#[test]
fn failed_save_retry_and_uncertain_save() {
    for enabled in [false, true] {
        for before in [false, true] {
            let f = Fixture::new();
            if !enabled {
                f.run(true);
            }
            f.db.borrow_mut().fail_before = before;
            f.db.borrow_mut().fail_after = !before;
            let status = f.run(enabled);
            assert_eq!(status.verified, !before);
            assert_eq!(status.changed, !before);
            if before {
                f.db.borrow_mut().fail_before = false;
                assert!(f.run(enabled).verified);
            } else {
                assert_eq!(read(&f.file(EXE))["recovered_save_error"], -1);
                assert_eq!(status.code, -1);
            }
        }
    }
}
#[test]
fn foreign_change_after_write_prevents_rollback() {
    let f = Fixture::new();
    f.db.borrow_mut().foreign = true;
    assert!(!f.run(true).verified);
    assert!(!f.run(false).verified);
    assert_eq!(f.db.borrow().writes, 1);
}
#[test]
fn migrate_old_exe_and_keep_its_journal() {
    let f = Fixture::new();
    f.legacy(OLD);
    let status = f.run(true);
    assert!(status.verified && status.changed);
    assert_eq!(f.db.borrow().profiles.len(), 2);
    assert!(recorded(&read(&f.file(OLD)), OLD, BRAND));
    assert!(recorded(&read(&f.file(EXE)), EXE, BRAND));
}
#[test]
fn disabled_legacy_and_foreign_legacy() {
    let f = Fixture::new();
    f.legacy(EXE);
    let status = f.run(false);
    assert!(status.verified && status.changed);
    assert_eq!(status.state, "disabled");
    assert!(f.db.borrow().profiles.is_empty());
    let f = Fixture::new();
    f.legacy(EXE);
    f.db.borrow_mut().profiles[0].1.exclusive = None;
    for enabled in [true, false] {
        assert!(!f.run(enabled).changed);
    }
    assert_eq!(f.db.borrow().writes, 1);
}
#[test]
fn legacy_target_collision_is_preserved() {
    let f = Fixture::new();
    f.legacy(EXE);
    f.db.borrow_mut().profiles.push((
        OLD.into(),
        Profile {
            name: name(BRAND, &suffix(EXE)),
            handle: 7,
            exclusive: None,
            force_off: true,
        },
    ));
    for enabled in [true, false] {
        assert!(!f.run(enabled).changed);
    }
    assert_eq!(f.db.borrow().writes, 1);
}
#[test]
fn interrupted_rename_recovers_without_second_write() {
    let f = Fixture::new();
    f.legacy(EXE);
    f.db.borrow_mut().fail_before = true;
    assert_eq!(f.run(true).state, "failed");
    let pending = read(&f.file(EXE));
    assert!(valid_uuid(&pending["brand_migration"]["transaction_uuid"]));
    f.db.borrow_mut().fail_before = false;
    f.db.borrow_mut().fail_after = true;
    assert!(f.run(true).verified);
    assert_eq!(read(&f.file(EXE))["recovered_save_error"], -1);
    atomic_write(&f.file(EXE), &pending, false).unwrap();
    let status = f.run(true);
    assert!(status.changed && status.verified);
    assert_eq!(f.db.borrow().writes, 3);
    assert!(recorded(&read(&f.file(EXE)), EXE, BRAND));
}

/// A két munkamenet kizárólag lekérdez. A configure, create, delete és save itt nem hívható meg.
#[test]
#[ignore = "NVIDIA-illesztőprogram szükséges. A próba nem ír profilt."]
fn read_only_native_driver() -> Result<()> {
    let target = std::env::var_os("GPT_TEST_BUNDLE")
        .filter(|value| !value.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR")).join("dist/rust/GPTTranslator.exe")
        });
    let exe = crate::config::windows_path(&target);
    let lookup = || -> Result<_> {
        let mut driver = nvapi::Driver::open()?;
        let by_name = driver.profile(&name(BRAND, &suffix(&exe)))?;
        let by_path = driver.application(&exe)?;
        Ok((by_name.map(|p| p.force_off), by_path.map(|p| p.force_off)))
    };
    let before = lookup()?;
    assert_eq!(before, lookup()?);
    println!("Az NVAPI mindkét olvasási munkamenete sikerült.");
    Ok(())
}
