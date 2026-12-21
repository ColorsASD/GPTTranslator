//! Az éles eseményhurok és a csomagolt WebEngine közös, hálózat nélküli próbája.
mod desktop;
mod previews;
mod web;
use crate::{
    app::App,
    config::{self, Settings, Store},
    delivery,
    log::Log,
    ocr,
    ocr::Engine,
    runtime::{Args, Qt, Runtime},
    ui,
};
use anyhow::{bail, ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

const OLD: &str = include_str!("../tests/fixtures/fixture.html");
const MODERN: &str = include_str!("../tests/fixtures/modern_image_fixture.html");
const ANSWER: &str = "Offline fordítás elkészült.";
const MODERN_ANSWER: &str = "Modern képfordítás elkészült.";
fn wait(app: &mut App<'_>, seconds: u64, done: impl Fn(&App<'_>) -> bool) -> Result<()> {
    let start = Instant::now();
    loop {
        app.step(10);
        ensure!(!app.quit, "Az ablak váratlanul bezárult.");
        if done(app) {
            return Ok(());
        }
        ensure!(
            start.elapsed() < Duration::from_secs(seconds),
            "Az önteszt időtúllépése. Állapot: {}. Hiba: {}",
            app.qt.info()["status"],
            app.last_error
        );
    }
}
fn load(app: &mut App<'_>, html: &str) -> Result<()> {
    app.navigate(Some(html));
    wait(app, 20, |a| a.ready && !a.loading)
}
fn eval(app: &mut App<'_>, script: &str) -> Result<Value> {
    let id = app.js(script, true);
    ensure!(id != 0, "Az oldal eredete nem engedélyezett.");
    callback(app, id)
}
fn callback(app: &mut App<'_>, id: u32) -> Result<Value> {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        let mut answer = None;
        for event in app.qt.step(10) {
            if event["event"] == "js" && event["id"] == id {
                answer = Some(event["data"].clone());
            } else {
                app.event(&event)?;
            }
        }
        if let Some(v) = answer {
            return Ok(v);
        }
    }
    bail!("Nincs JavaScript-visszahívás.")
}
fn dataset(app: &mut App<'_>) -> Result<Value> {
    Ok(serde_json::from_str(
        eval(app, "JSON.stringify({...document.body.dataset})")?
            .as_str()
            .context("Hiányzó DOM-állapot.")?,
    )?)
}
fn counter(dom: &Value, key: &str) -> Option<u32> {
    dom[key].as_str()?.parse().ok()
}
fn clipboard(app: &App<'_>) -> Value {
    app.qt.call("testClipboard", json!({}))
}
fn stored(app: &mut App<'_>, expected: &str, copy: bool) -> Result<()> {
    wait(app, 40, |a| !a.busy() && a.capture.count() == 0)?;
    ensure!(
        app.last_error.is_empty(),
        "A kézbesítés hibája: {}",
        app.last_error
    );
    ensure!(
        app.translation.text == expected && !app.translation.latest.is_empty(),
        "Hibás vagy hiányzó fordítás."
    );
    ensure!(
        Store::open(&app.store.root)?.text() == expected,
        "A mentett fordítás eltér."
    );
    if copy {
        ensure!(
            clipboard(app)["text"] == expected,
            "Hibás Qt-memóriavágólap."
        );
    }
    Ok(())
}
fn click(app: &mut App<'_>, name: &str) {
    app.qt.call("click", json!({"text":name}));
    app.step(10);
}
fn test_ui(app: &mut App<'_>, cli: &Args, report: &mut Value) -> Result<()> {
    let info = app.qt.info();
    report["qt"] = info["qt"].clone();
    report["platform"] = info["platform"].clone();
    ensure!(
        info["platform"] == "offscreen" && info["testClipboard"] == true,
        "Az önteszthez a Qt elkülönített felülete szükséges."
    );
    ensure!(
        info["private"] == true
            && info["clipboard"] == false
            && info["tray"] == false
            && app.isolated
            && app.offline
    );
    ensure!(
        info["aligned"] == true
            && info["width"] == 1680
            && info["height"] == 900
            && info["title"] == "GPTTranslator"
    );
    report["checks"]["isolated_profile_and_clipboard"] = json!(true);
    let warning = "a-privát-üzenet-szövege-nem-naplózható";
    app.qt.call("testWarning", json!({"text":warning}));
    let mut found = false;
    for ev in app.qt.step(1) {
        if ev["event"] == "qt_message"
            && ev["code"] == 1
            && ev["text_length"] == warning.encode_utf16().count()
        {
            ensure!(!ev.to_string().contains(warning));
            found = true;
        }
        app.event(&ev)?;
    }
    ensure!(found, "A Qt figyelmeztetés metaadata hiányzik.");
    report["checks"]["qt_warning_metadata_only"] = json!(true);
    click(app, "menu_button");
    ensure!(
        app.drawer && app.qt.info()["drawer"] == true && app.qt.info()["browserFocus"] == false
    );
    let initial = app.settings.clone();
    app.qt.call(
        "testKey",
        json!({"text":"screen_clip_hotkey","vk":0x4B,"key":0x4B,"mods":0x04000000}),
    );
    app.step(10);
    ensure!(ui::read(app.qt, &initial).screen_clip_hotkey == "Ctrl+K");
    report["checks"]["hotkey_editor_keypress"] = json!(true);
    for (key, vk, mods, repeat, expected) in [
        (0x01000001, 0, 0, false, "Tab"),
        (0x01000020, 0, 0, false, "Tab"),
        (0x41, 0x41, 0, true, "Tab"),
        (0x01000047, 0, 0, false, "F24"),
        (0x2b, 0, 0x20000000, false, "Num +"),
        (0x2a, 0xbd, 0x4c000000, false, "AltGr+VK_BD"),
        (0x2a, 0xbd, 0x0c000000, false, "Ctrl+Alt+VK_BD"),
        (0x01000086, 0, 0, false, "MediaPlayPause"),
        (0x41, 0x05, 0, false, "MediaPlayPause"),
        (0x4b, 0, 0x04000000, false, "Ctrl+K"),
    ] {
        app.qt.call(
            "testKey",
            json!({"text":"screen_clip_hotkey","vk":vk,"key":key,"mods":mods,"repeat":repeat}),
        );
        app.step(10);
        ensure!(
            ui::read(app.qt, &initial).screen_clip_hotkey == expected,
            "Hibás gyorsgomb a Qt billentyűeseménye után ({expected})."
        );
    }
    report["checks"]["hotkey_fallback_keypad_modifiers_and_repeat"] = json!(true);
    app.qt.call(
        "testSide",
        json!({"text":"screen_clip_hotkey","mods":0x04000000}),
    );
    app.qt.call(
        "testSide",
        json!({"text":"quick_chat_hotkey","mods":0x02000000,"value":true}),
    );
    app.qt.call(
        "testKey",
        json!({"text":"type_out_hotkey","vk":0x71,"key":0x01000031}),
    );
    app.step(10);
    let recorded = ui::read(app.qt, &initial);
    ensure!(
        recorded.screen_clip_hotkey == "Ctrl+Mouse 4"
            && recorded.quick_chat_hotkey == "Shift+Mouse 5"
            && recorded.type_out_hotkey == "F2"
    );
    report["checks"]["hotkey_editor_mouse_buttons"] = json!(true);
    let qt = app.qt;
    let toggle = || -> Result<()> {
        let controls = qt.call("testSettings", json!({}));
        ensure!(
            controls["buttons"] == 10 && controls["inaccessible"] == json!([]),
            "Nem érhető el minden beállítás. {controls}"
        );
        Ok(())
    };
    toggle()?;
    let toggled = Settings {
        monitoring_enabled: !initial.monitoring_enabled,
        keep_chatgpt_in_background: !initial.keep_chatgpt_in_background,
        game_mode_enabled: !initial.game_mode_enabled,
        copy_response_to_clipboard: !initial.copy_response_to_clipboard,
        ocr_text_from_clipboard_image: !initial.ocr_text_from_clipboard_image,
        webview_gpu_acceleration_enabled: !initial.webview_gpu_acceleration_enabled,
        nvidia_mouse_lag_fix_enabled: !initial.nvidia_mouse_lag_fix_enabled,
        screen_clip_hotkey_enabled: !initial.screen_clip_hotkey_enabled,
        quick_chat_hotkey_enabled: !initial.quick_chat_hotkey_enabled,
        type_out_hotkey_enabled: !initial.type_out_hotkey_enabled,
        ..recorded
    };
    ensure!(ui::read(app.qt, &initial) == toggled && initial.restart_for(&toggled));
    let form = Settings {
        overlay_opacity_percent: 73,
        overlay_duration_seconds: 12,
        page_ready_timeout_ms: 13250,
        prompt_template: "Őrzött mintaszöveg".into(),
        ..toggled
    };
    ui::fill(app.qt, &form);
    ensure!(ui::read(app.qt, &initial) == form, "Eltérő űrlapmező.");
    click(app, "save_settings_button");
    ensure!(app.store.settings() == form && Store::open(&app.store.root)?.settings() == form);
    app.quick("Ne legyen elküldve.")?;
    ensure!(!app.busy() && dataset(app)?["submitCount"] == "0");
    click(app, "reset_defaults_button");
    ensure!(app.store.settings() == Settings::default() && !app.restart);
    if let Some(dir) = &cli.preview {
        previews::window(app, dir)?;
    }
    app.qt.call("size", json!({"width":1080,"height":720}));
    wait(app, 3, |a| a.qt.info()["oneColumn"] == true)?;
    ensure!(app.qt.info()["aligned"] == true && app.qt.info()["scrollX"] == 0);
    toggle()?;
    toggle()?;
    ensure!(ui::read(app.qt, &initial) == Settings::default());
    report["checks"]["settings_all_controls_and_scrolling"] = json!(true);
    app.qt
        .call("testKey", json!({"text":"drawer_panel","key":0x01000000}));
    app.step(10);
    ensure!(!app.drawer && app.qt.info()["browserFocus"] == true);
    click(app, "menu_button");
    app.qt.call("size", json!({"width":1680,"height":900}));
    click(app, "close_drawer_button");
    ensure!(!app.drawer && app.qt.info()["browserFocus"] == true);
    ui::fill(app.qt, &initial);
    click(app, "save_settings_button");
    ensure!(app.settings == initial);
    click(app, "menu_button");
    click(app, "open_chatgpt_button");
    ensure!(!app.drawer && app.qt.info()["browserFocus"] == true && !app.ready);
    app.event(&json!({"event":"start"}))?;
    click(app, "send_prompt_now_button");
    ensure!(app.busy() && app.current.is_none());
    app.event(&json!({"event":"load","ok":false,"url":config::HOME}))?;
    ensure!(!app.busy() && !app.ready && app.last_error.contains("nem töltődött be"));
    ensure!(app.qt.call("testWarningBox", json!({}))["text"] == app.last_error);
    app.step(10);
    app.event(&json!({"event":"start"}))?;
    click(app, "send_prompt_now_button");
    ensure!(app.busy() && app.current.as_ref().is_some_and(|d| !d.launched));
    app.event(&json!({"event":"load","ok":false,"url":config::HOME}))?;
    ensure!(!app.busy() && app.current.is_none());
    ensure!(app.qt.call("testWarningBox", json!({}))["text"] == app.last_error);
    app.step(10);
    ensure!(app.qt.call("testWarningBox", json!({}))["text"].is_null());
    click(app, "open_chatgpt_button");
    load(app, OLD)?;
    ensure!(app.ready && !app.busy() && dataset(app)?["submitCount"] == "0");
    report["checks"]["page_failure_releases_manual_action_and_allows_reload"] = json!(true);
    report["checks"]["chatgpt_header_returns_to_browser"] = json!(true);
    report["checks"]["settings_save_reset_geometry_and_disabled_monitoring"] = json!(true);
    app.qt.call(
        "quick",
        json!({"value":true,"text":"Árvíztűrő tükörfúrógép"}),
    );
    app.step(20);
    ensure!(app.qt.info()["quick"] == true);
    app.qt
        .call("testKey", json!({"key":0x01000004,"mods":0x04000000}));
    ensure!(app.qt.info()["quickText"] == "Árvíztűrő tükörfúrógép\n");
    app.qt.call("testKey", json!({"key":0x01000000}));
    app.step(10);
    ensure!(app.qt.info()["quick"] == false);
    report["checks"]["quick_chat_window"] = json!(true);
    previews::quick(app, cli, report)?;
    Ok(())
}

pub fn exercise(
    app: &mut App<'_>,
    runtime: &Runtime,
    cli: &Args,
    report: &mut Value,
) -> Result<()> {
    load(app, OLD)?;
    ensure!(eval(app, "window.__gptTranslatorDeliverVersion")? == delivery::VERSION);
    report["checks"]["window_and_webengine_start"] = json!(true);
    test_ui(app, cli, report)?;
    desktop::profile_and_tray(app, report)?;
    desktop::overlay(app, report)?;
    desktop::late_responses(app, report)?;
    load(app, OLD)?;
    let start = Instant::now();
    let mut cycles = 0;
    while cycles < 3 || start.elapsed() < Duration::from_secs(cli.seconds as u64) {
        app.qt.call("quick",json!({"value":true,"text":format!("Offline teszt {cycles}: Árvíztűrő /spawn <b>GG</b>")}));
        if cycles == 0 {
            for _ in 0..2 {
                app.qt.call("testKey", json!({"key":0x01000004}));
            }
            app.step(10);
        } else {
            click(app, "submit_button");
        }
        stored(app, ANSWER, true)?;
        cycles += 1;
        ensure!(
            counter(&dataset(app)?, "submitCount") == Some(cycles),
            "Ismételt vagy hiányzó küldés."
        );
        ensure!(
            eval(
                app,
                "document.querySelector('main > div:last-of-type').textContent"
            )? == ANSWER
        );
        report["cycles"] = json!(cycles);
        click(app, "menu_button");
        ensure!(app.drawer);
        click(app, "close_drawer_button");
        app.qt.flag("hide", true);
        wait(app, 2, |a| a.hidden)?;
        app.qt.flag("show", true);
        wait(app, 2, |a| !a.hidden)?;
    }
    report["checks"]["repeated_quick_chat_response_storage_overlay_hide_show"] = json!(true);
    app.stop_current();
    desktop::hotkeys(app, report)?;
    for (glyphs, expected) in [
        ("Ő Ű ő ű", Some("Ő Ű ő ű")),
        ("Ö Ü ö ü", None),
        ("Ó Ú ó ú", None),
    ] {
        let generated = app.qt.call("sample", json!({"text":glyphs}));
        let bytes = STANDARD.decode(generated["png"].as_str().context("Hiányzó ékezetpróba.")?)?;
        ensure!(
            ocr::check_marks(&bytes)?.as_deref() == expected,
            "Az ékezetek megkülönböztetése hibás ({glyphs})."
        );
    }
    report["checks"]["double_acute_marks_distinguished_from_umlaut"] = json!(true);
    let image = app.qt.call("sample", json!({"text":"Hello gamer"}))["png"]
        .as_str()
        .context("Hiányzó mintakép.")?
        .to_owned();
    let mut settings = app.settings.clone();
    settings.screen_clip_hotkey_enabled = true;
    ui::fill(app.qt, &settings);
    ensure!(
        clipboard(app)["offscreen"] == true,
        "Hiányzik az elkülönített Qt-vágólap."
    );
    app.qt.call("testImage", json!({"text":image}));
    app.step(10);
    ensure!(app.capture.count() == 0 && counter(&dataset(app)?, "submitCount") == Some(cycles));
    app.arm();
    app.qt.call("testOversize", json!({}));
    app.step(10);
    ensure!(
        app.last_error.contains("40 millió")
            && app.capture.count() == 0
            && clipboard(app)["armed"] == false
    );
    app.last_error.clear();
    app.arm();
    app.qt
        .call("testClipboard", json!({"text":"Csak egy próbaszöveg."}));
    app.step(10);
    ensure!(app.capture.count() == 0 && clipboard(app)["armed"] == true);
    app.qt.call("testImage", json!({"text":"bm8gaW1hZ2U="}));
    app.qt.call("testImage", json!({"text":image}));
    app.qt.call("testImage", json!({"text":image}));
    app.step(10);
    ensure!(app.capture.count() == 1);
    stored(app, ANSWER, true)?;
    let dom = dataset(app)?;
    ensure!(dom["fileCount"] == "1" && counter(&dom, "submitCount") == Some(cycles + 1));
    app.image(image.clone())?;
    ensure!(app.capture.count() == 0);
    report["checks"]["clipboard_requires_screen_clip_hotkey"] = json!(true);
    report["checks"]["offscreen_qt_clipboard_size_limit_image_and_text"] = json!(true);
    report["checks"]["png_attachment_native_pipeline"] = json!(true);

    load(app, MODERN)?;
    let mut ids = std::collections::HashSet::new();
    for count in 1..=3 {
        if count == 2 {
            app.qt.flag("hide", true);
            wait(app, 2, |a| a.hidden)?;
        }
        app.arm();
        app.image(image.clone())?;
        ensure!(app.translation.text.is_empty());
        stored(app, MODERN_ANSWER, true)?;
        let dom = dataset(app)?;
        ensure!(
            counter(&dom, "submitCount") == Some(count)
                && dom["fileCount"] == "1"
                && dom["promptLength"] == "0"
                && dom["finished"] == "true",
            "A modern képküldés állapota eltér."
        );
        ensure!(ids.insert(app.translation.latest.clone()));
        if count == 2 {
            let info = app.qt.info();
            ensure!(
                info["overlay"] == true && info["plain"] == true,
                "Hiányzó háttér-overlay."
            );
            app.qt.flag("show", true);
            wait(app, 2, |a| !a.hidden)?;
        }
    }
    ensure!(
        eval(
            app,
            r#"document.querySelectorAll('[data-chatgpt-search-unit-key^="modern-user-unit-"] div[role="button"] > img[data-state]').length"#
        )? == 3
    );
    ensure!(
        eval(
            app,
            r#"document.querySelectorAll('main [data-conversation-role="user"],main [data-message-author-role="user"]').length"#
        )? == 0
    );
    for name in [
        "role_heading_image_response_binding",
        "clickable_image_response_binding",
        "unmarked_user_heading_image_response_binding",
        "hidden_window_translation_overlay",
    ] {
        report["checks"][name] = json!(true);
    }
    report["modernImageRequests"] = json!(3);
    app.quick("Modern szöveges önteszt: Árvíztűrő /spawn")?;
    stored(app, MODERN_ANSWER, true)?;
    let dom = dataset(app)?;
    ensure!(
        dom["submitCount"] == "4"
            && dom["fileCount"] == "0"
            && dom["promptLength"] != "0"
            && ids.insert(app.translation.latest.clone())
    );
    report["modernTextRequests"] = json!(1);
    report["checks"]["modern_image_then_text_current_response_storage"] = json!(true);

    load(app, OLD)?;
    settings.copy_response_to_clipboard = false;
    ui::fill(app.qt, &settings);
    app.qt.call("testClipboard", json!({"text":"Változatlan"}));
    app.arm();
    app.image(image.clone())?;
    stored(app, ANSWER, false)?;
    ensure!(clipboard(app)["text"] == "Változatlan");
    report["checks"]["typing_cache_without_copy"] = json!(true);
    app.stop_current();
    click(app, "send_prompt_now_button");
    wait(app, 20, |a| !a.busy())?;
    ensure!(
        dataset(app)?["submitCount"] == "2"
            && app.translation.text == ANSWER
            && clipboard(app)["text"] == "Változatlan"
    );
    report["checks"]["manual_prompt"] = json!(true);
    if let Some(dir) = &cli.models {
        let local = app.store.root.join("ocr");
        fs::create_dir_all(&local)?;
        for (i, (file, _, _)) in ocr::models::FILES.iter().enumerate() {
            fs::write(local.join(file), ocr::models::read(dir, i, false)?)?;
        }
        let bytes = STANDARD.decode(&image)?;
        // A WinRT OCR több szálú COM-környezetet használ, a Qt GUI-szála STA.
        let data = runtime.path.join("data");
        let (one, two) =
            std::thread::spawn(move || Engine::new(&local, &data, false)?.probe(&bytes))
                .join()
                .map_err(|_| anyhow::anyhow!("Az OCR-próba megszakadt."))??;
        report["ocr"] = json!({"expected":"Hello gamer","rapidocr":one,"windows":two});
        ensure!(
            one == "Hello gamer" && two == "Hello gamer",
            "Eltérő natív OCR-eredmény."
        );

        report["checks"]["native_rapidocr_and_windows_inference"] = json!(true);
        settings.ocr_text_from_clipboard_image = true;
        ui::fill(app.qt, &settings);
        app.arm();
        app.image(image.clone())?;
        stored(app, ANSWER, false)?;
        ensure!(dataset(app)?["fileCount"] == "0");
        let text = eval(
            app,
            "[...document.querySelectorAll('[data-message-author-role=user]')].at(-1).textContent",
        )?;
        ensure!(text.as_str().is_some_and(
            |s| s.starts_with("OCR candidates from the same image:\n\n1.\nHello gamer")
        ));
        report["checks"]["ocr_worker_and_text_submission"] = json!(true);
    } else {
        report["ocr"] =
            json!({"tested":false,"reason":"A --self-test-model-dir nem lett megadva."});
    }
    app.stop_current();
    ensure!(!app.hooks.active() && app.qt.info()["blocked"] == 0);
    report["checks"]["no_network_requests_or_native_hotkeys"] = json!(true);
    if cli.full {
        web::exercise(app, report)?;
    }
    desktop::close(app, report)?;
    Ok(())
}

pub fn run(args: &Args, root: &Path, runtime: &Runtime, qt: Qt, log: &Log) -> Result<()> {
    let mut report = json!({"startedAt":config::now(),"version":config::VERSION,"frozen":crate::runtime::BUNDLED,
        "mode":"offline fixture; no live ChatGPT requests","checks":{},"cycles":0,"passed":false});
    let started = Instant::now();
    let result = (|| -> Result<()> {
        report["package"] = crate::runtime::package_evidence()?;
        let mut store = Store::open(root)?;
        let s = Settings::isolated(true);
        store.set("settings", json!(s))?;
        qt.app(runtime, &s, true, true)?;
        report["checks"]["qt_chromium_flags_applied"] = json!(true);
        let mut app = App::new(&qt, log, store, &runtime.path, true, true)?;
        exercise(&mut app, runtime, args, &mut report)
    })();
    drop(qt);
    ensure!(
        !root.join("example/GPTTranslator/instance.lock").exists()
            && !root.join("example/Gamer Translator/instance.lock").exists(),
        "A profilzár kilépéskor megmaradt."
    );
    report["checks"]["clean_window_shutdown"] = json!(true);
    report["passed"] = json!(result.is_ok());
    if let Err(e) = &result {
        report["error"] = json!(format!("{e:#}"));
    }
    report["durationSeconds"] = json!(started.elapsed().as_secs_f64());
    report["finishedAt"] = json!(config::now());
    config::atomic_write(
        &std::path::absolute(args.report.as_ref().unwrap())?,
        &report,
        false,
    )?;
    result
}

/// A nyilvános kezdőoldal próbája csak a lap állapotát olvassa. Nincs üzenet,
/// bejelentkezés, engedélyezés vagy a betöltött oldal szövegének kiírása.
pub fn staging(app: &mut App<'_>, path: &Path) -> Result<()> {
    let info = app.qt.info();
    ensure!(
        app.isolated
            && !app.offline
            && info["platform"] == "offscreen"
            && info["private"] == true
            && info["stagingControlsLocked"] == true
            && info["clipboard"] == false
            && info["tray"] == false
            && !app.hooks.active()
            && !app.settings.monitoring_enabled
    );
    let start = Instant::now();
    let mut report = json!({
        "startedAt":config::now(),"version":config::VERSION,"qt":info["qt"],"frozen":crate::runtime::BUNDLED,
        "private":true,"platform":info["platform"],"stagingControlsLocked":true,"trustedOrigin":false,"automationReady":false,
        "composer":false,"deliveryStarted":false,"passed":false
    });
    let result = (|| -> Result<()> {
        while start.elapsed() < Duration::from_secs(45) {
            app.step(50);
            ensure!(!app.quit && !app.busy() && app.current.is_none() && !app.hooks.active());
            report["trustedOrigin"] = json!(delivery::origin(&app.url).is_some());
            if app.loading || !app.ready {
                continue;
            }
            let status = eval(
                app,
                r#"(() => ({
                ready: document.readyState === 'complete',
                composer: !!document.querySelector('#prompt-textarea,main [contenteditable="true"],form textarea'),
                installed: typeof window.__gptTranslatorDeliver === 'function'
                    && window.__gptTranslatorDeliverVersion
            }))()"#,
            )?;
            report["automationReady"] = json!(status["installed"] == delivery::VERSION);
            report["documentComplete"] = status["ready"].clone();
            report["composer"] = status["composer"].clone();
            if report["automationReady"] == true
                && status["ready"] == true
                && status["composer"] == true
            {
                return Ok(());
            }
            for _ in 0..10 {
                app.step(50);
            }
        }
        bail!("A kezdőoldal vagy a beviteli mező nem vált elérhetővé a próba határidején belül.")
    })();
    report["deliveryStarted"] = json!(app.current.is_some() || !app.translation.latest.is_empty());
    report["passed"] = json!(result.is_ok() && report["deliveryStarted"] == false);
    report["durationSeconds"] = json!(start.elapsed().as_secs_f64());
    report["finishedAt"] = json!(config::now());
    config::atomic_write(&std::path::absolute(path)?, &report, false)?;
    result?;
    ensure!(report["passed"] == true);
    Ok(())
}
