//! Helyi ablak- és példánykezelés. A tálcamenü nincs kitéve a Windows asztalára.
use super::*;
use crate::delivery::{Delivery, Job, Kind};

pub(super) fn profile_and_tray(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    let base = app.store.root.join("example");
    let source = base.join("Gamer Translator");
    let target = base.join("GPTTranslator");
    let data = source.join("browser/storage");
    fs::create_dir_all(&data)?;
    fs::write(data.join("example.txt"), "Teszt böngészőprofil")?;
    fs::create_dir_all(source.join("ocr"))?;
    fs::write(source.join("ocr/example"), "Helyi modellminta")?;
    let mut store = Store::open(&source)?;
    store.set("lastTranslatedText", json!("Átvett fordítás 🦀"))?;
    store.set("settings",json!({"overlayOpacityPercent":68,"promptTemplate":"Egyéni prompt","screenClipHotkey":"F5"}))?;
    let old = std::slice::from_ref(&source);
    ensure!(app.qt.prepare_profile(&target, old)?);
    let restored = Store::open(&target)?;
    ensure!(
        restored.text() == "Átvett fordítás 🦀"
            && restored.settings().overlay_opacity_percent == 68
    );
    ensure!(
        restored.settings().prompt_template == "Egyéni prompt"
            && restored.settings().screen_clip_hotkey == "Alt+C"
    );
    ensure!(
        fs::read(data.join("example.txt"))?
            == fs::read(target.join("browser/storage/example.txt"))?
    );
    ensure!(fs::read(source.join("ocr/example"))? == fs::read(target.join("ocr/example"))?);
    ensure!(source.join("instance.lock").exists() && target.join("instance.lock").exists());
    ensure!(
        !app.qt.prepare_profile(&target, old)?,
        "A második példány is hozzáfér a profilhoz."
    );
    report["checks"]["migration_real_qlockfile_settings_models_browser_without_merge"] =
        json!(true);
    app.qt.instance(&target, true)?;
    app.qt.flag("hide", true);
    wait(app, 2, |a| a.hidden)?;
    app.qt.instance(&target, false)?;
    wait(app, 3, |a| !a.hidden)?;
    report["checks"]["secondary_activation_through_local_socket"] = json!(true);
    app.qt.call("testTray", json!({"text":"close"}));
    wait(app, 2, |a| a.hidden)?;
    ensure!(app.qt.info()["tray"] == true);
    ensure!(app.qt.call("testTray", json!({"text":"double"}))["action"] == "Megjelenítés");
    wait(app, 2, |a| !a.hidden)?;
    ensure!(app.qt.call("testTray", json!({"text":"toggle"}))["action"] == "Eltüntetés");
    wait(app, 2, |a| a.hidden)?;
    app.qt.call("testTray", json!({"text":"toggle"}));
    wait(app, 2, |a| !a.hidden)?;
    report["checks"]["tray_close_double_click_and_menu"] = json!(true);
    Ok(())
}
pub(super) fn close(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    app.qt.call("testTray", json!({"text":"exit"}));
    app.step(20);
    ensure!(app.quit && !app.run()?);
    report["checks"]["tray_exit_without_restart"] = json!(true);
    Ok(())
}
pub(super) fn late_responses(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    load(app, OLD)?;
    let mut settings = app.settings.clone();
    settings.keep_chatgpt_in_background = false;
    settings.game_mode_enabled = true;
    let original = app.settings.clone();
    app.settings = settings;
    app.qt.flag("hide", true);
    wait(app, 2, |a| a.hidden)?;
    for mode in ["done", "deadline", "idle", "empty", "superseded"] {
        let job = Job::new(Kind::Quick, "teszt".into(), String::new(), &app.settings);
        app.invalidate(&job.id, "quick_chat")?;
        let mut d = Delivery::new(job);
        d.launched = true;
        let key = "offline-follow-key";
        let time = Instant::now();
        d.follow_up(key, time);
        if mode == "idle" {
            d.notified = true;
            d.follow.as_mut().unwrap().activity = time - Duration::from_secs(21);
        } else if matches!(mode, "deadline" | "empty") {
            d.follow.as_mut().unwrap().start = time - Duration::from_secs(121);
        } else {
            d.follow.as_mut().unwrap().start = time - Duration::from_secs(22);
        }
        let progress = json!({"kind":"assistant_response","seq":5,"text":"Későn érkező végleges válasz.","complete":true,"done":mode=="done"});
        let value = if mode == "empty" {
            "null".to_string()
        } else {
            json!(progress.to_string()).to_string()
        };
        app.current = Some(d);
        app.sync_view(true);
        let info = app.qt.info();
        ensure!(info["active"] == true && info["host"] == true && info["refresh"] == 40);
        eval(app,&format!("window.__gptTranslatorProgress??=Object.create(null); window.__gptTranslatorProgress['{key}']={value}; true"))?;
        if mode == "superseded" {
            app.invalidate(&config::id(), "image")?;
        }
        wait(app, 4, |a| a.current.is_none())?;
        if matches!(mode, "empty" | "superseded") {
            ensure!(app.translation.text.is_empty() && app.store.text().is_empty());
        } else {
            ensure!(
                app.translation.text == "Későn érkező végleges válasz.",
                "A késői válasz elveszett ({mode})."
            );
            let clip = clipboard(app);
            ensure!(
                clip["offscreen"] == true,
                "Nem érhető el a Qt elkülönített vágólapja ({mode})."
            );
            ensure!(
                clip["text"] == app.translation.text,
                "A késői válasz nem került a vágólapra ({mode}, {} karakter).",
                clip["text"].as_str().unwrap_or_default().len()
            );
        }
        ensure!(app.qt.info()["refresh"] == 0);
    }
    app.qt.flag("show", true);
    wait(app, 2, |a| !a.hidden)?;
    app.settings = original;
    report["checks"]["late_response_done_deadlines_and_new_request"] = json!(true);
    report["checks"]["game_mode_hidden_refresh_and_suspend"] = json!(true);
    Ok(())
}

// A művelet feldolgozásához szükséges Windows-hívásoknak itt nincs rendszerhatásuk.
#[derive(Default)]
struct TestDesktop {
    launches: u32,
    allow_snip: bool,
    activated: usize,
    focus: usize,
    modifiers: u8,
    received: String,
    request: String,
}
impl crate::input::Desktop for TestDesktop {
    fn open_snip(&mut self) -> bool {
        self.launches += 1;
        self.allow_snip
    }
    fn activate(&mut self, handle: usize) {
        self.activated = handle;
    }
    fn focus(&self) -> usize {
        self.focus
    }
    fn modifiers(&self) -> u8 {
        self.modifiers
    }
    fn write(&mut self, target: usize, c: char, request: &str, _: &mut Option<bool>) -> bool {
        if target != self.focus || request != self.request {
            return false;
        }
        self.received.push(c);
        true
    }
}
pub(super) fn hotkeys(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    use crate::input::{Action, Event};
    let mut device = TestDesktop {
        focus: 23,
        request: app.translation.latest.clone(),
        ..TestDesktop::default()
    };
    let press = |action| Event::Trigger {
        action,
        generation: app.hooks.generation(),
        target: 23,
        revision: app.translation.revision,
    };
    let capture = press(Action::Clip);
    let quick = press(Action::Quick);
    let typing = press(Action::Type);
    let initial = app.settings.clone();
    app.handle_input(capture.clone(), &mut device);
    ensure!(device.launches == 0, "A letiltott képkivágó elindult.");
    let enabled = Settings {
        screen_clip_hotkey_enabled: true,
        quick_chat_hotkey_enabled: true,
        type_out_hotkey_enabled: true,
        ..initial.clone()
    };
    ui::fill(app.qt, &enabled);
    app.handle_input(capture.clone(), &mut device);
    ensure!(device.launches == 1 && app.last_error.contains("képkivágó"));
    app.image("AA==".into())?;
    ensure!(app.capture.count() == 0);
    app.last_error.clear();
    device.allow_snip = true;
    device.modifiers = 1;
    app.handle_input(quick.clone(), &mut device);
    app.tick_input(Instant::now(), &mut device);
    ensure!(app.qt.info()["quick"] == false);
    device.modifiers = 0;
    app.tick_input(Instant::now(), &mut device);
    ensure!(app.qt.info()["quick"] == true && device.activated != 0);
    app.handle_input(quick, &mut device);
    app.tick_input(Instant::now(), &mut device);
    ensure!(app.qt.info()["quick"] == false);
    report["checks"]["hotkey_quick_chat_and_snipping_failure"] = json!(true);
    ensure!(app.translation.text == ANSWER);
    app.handle_input(typing.clone(), &mut device);
    app.handle_input(capture.clone(), &mut device);
    let now = Instant::now();
    for index in 0..ANSWER.chars().count() {
        app.tick_input(now + Duration::from_millis(13 * index as u64), &mut device);
        ensure!(
            device.launches == 1,
            "A képkivágás megelőzte a begépelés végét."
        );
    }
    app.tick_input(now + Duration::from_secs(2), &mut device);
    ensure!(device.received == ANSWER && device.launches == 2);
    app.handle_input(Event::Cancel, &mut device);
    app.image("AA==".into())?;
    ensure!(app.capture.count() == 0);
    report["checks"]["typing_cached_reply_then_deferred_snipping_and_escape"] = json!(true);
    device.received.clear();
    app.handle_input(typing.clone(), &mut device);
    app.tick_input(Instant::now(), &mut device);
    device.focus = 42;
    app.tick_input(Instant::now() + Duration::from_millis(20), &mut device);
    ensure!(
        device.received == "O"
            && app.qt.info()["status"]
                .as_str()
                .is_some_and(|s| s.contains("aktív ablak"))
    );
    device.focus = 23;
    app.invalidate(&config::id(), "quick_chat")?;
    app.handle_input(typing, &mut device);
    app.tick_input(Instant::now(), &mut device);
    ensure!(device.received == "O" && app.store.text().is_empty());
    report["checks"]["typing_focus_change_and_obsolete_request"] = json!(true);
    ui::fill(app.qt, &initial);
    app.settings = initial;
    Ok(())
}

pub(super) fn overlay(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    let original = app.settings.clone();
    app.settings.overlay_opacity_percent = 73;
    app.settings.overlay_duration_seconds = 1;
    let message = "<b>Árvíz</b> 🦀\nKész.";
    app.overlay(message, false);
    ensure!(app.qt.info()["overlay"] == false);
    app.qt.flag("hide", true);
    wait(app, 2, |a| a.hidden)?;
    app.overlay("Betöltés...", true);
    app.step(15);
    let status = app.qt.call("testOverlay", json!({}));
    ensure!(status["visible"] == true && status["timeout"] == 0 && status["text"] == "Betöltés...");
    app.overlay(message, false);
    app.step(15);
    let shown = app.qt.call("testOverlay", json!({}));
    let width = shown["screenWidth"].as_i64().unwrap();
    let height = shown["screenHeight"].as_i64().unwrap();
    let expected = (width * 7 / 10).clamp(420, 1100);
    ensure!(
        shown["visible"] == true
            && shown["timeout"] == 1000
            && shown["transparent"] == true
            && shown["plain"] == true
            && shown["text"] == message
            && shown["width"] == expected
            && shown["left"] == ((width - expected) / 2).max(0)
            && shown["top"] == (height * 45 / 1000).max(28)
            && (shown["opacity"].as_f64().unwrap() - 0.73).abs() < 0.005,
        "Az overlay állapota eltér. {shown}"
    );
    wait(app, 3, |a| a.qt.info()["overlay"] == false)?;
    app.overlay("Betöltés...", true);
    app.qt.flag("show", true);
    wait(app, 2, |a| !a.hidden && a.qt.info()["overlay"] == false)?;
    app.settings = original;
    report["checks"]["overlay_position_plain_unicode_opacity_loading_and_expiry"] = json!(true);
    Ok(())
}
