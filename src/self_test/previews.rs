//! Az előnézet saját mintaképet és privát, hálózat nélküli profilt használ.
use super::*;

fn snapshot(app: &mut App<'_>, dir: &Path, name: &str, quick: bool, panel: bool) -> Result<()> {
    for _ in 0..5 {
        app.step(20);
    }
    ensure!(
        app.qt.call(
            "snapshot",
            json!({"text":dir.join(name),"quick":quick,"panel":panel})
        )["ok"]
            == true,
        "Az előnézet mentése sikertelen ({name})."
    );
    Ok(())
}

pub(super) fn window(app: &mut App<'_>, dir: &Path) -> Result<()> {
    fs::create_dir_all(dir)?;
    load(app, include_str!("../../tests/fixtures/preview.html"))?;
    app.qt.call("status",json!({"text":"Offline felületi előnézet.","last":Store::open(&app.store.root.join("preview"))?.status()}));
    for (width, height, name) in [(1672, 900, "desktop"), (1080, 720, "compact")] {
        app.qt.call("size", json!({"width":width,"height":height}));
        click(app, "close_drawer_button");
        ensure!(
            !app.drawer && app.qt.info()["width"] == width && app.qt.info()["height"] == height
        );
        snapshot(app, dir, &format!("browser-{name}.png"), false, false)?;
        click(app, "menu_button");
        ensure!(app.drawer && app.qt.info()["aligned"] == true && app.qt.info()["scrollX"] == 0);
        snapshot(app, dir, &format!("settings-{name}.png"), false, false)?;
    }
    Ok(())
}

pub(super) fn quick(app: &mut App<'_>, cli: &Args, report: &mut Value) -> Result<()> {
    let reference: Vec<serde_json::Map<String, Value>> =
        serde_json::from_str(include_str!("../../tests/fixtures/quick-chat-layouts.json"))?;
    let mut layouts = Vec::new();
    for (width, height, name, state) in [
        (1672, 900, "desktop", "empty"),
        (1080, 720, "compact", "text"),
        (800, 450, "small", "text"),
        (600, 600, "narrow", "text"),
        (1080, 720, "busy", "busy"),
        (800, 450, "error", "error"),
        (640, 360, "short", "text"),
        (640, 360, "short-error", "error"),
    ] {
        let text = if state == "empty" {
            ""
        } else {
            "Szia! A következő körben maradjunk együtt.\nÉn figyelem a bejáratot, te fedezd a lépcsőt."
        };
        let message = match state {
            "busy" => "Fordítás folyamatban...",
            "error" => "Írj be legalább egy sort a gyors chat elküldéséhez.",
            _ => "",
        };
        app.qt.call("quick",json!({"value":true,"text":text,"width":width,"height":height,"busy":state=="busy","message":message}));
        for _ in 0..3 {
            app.step(15);
        }
        if state == "busy" {
            for key in [0x01000000, 0x01000004] {
                app.qt.call("testKey", json!({"key":key}));
            }
            app.step(10);
            ensure!(!app.busy() && app.qt.info()["quick"] == true);
        }
        let mut layout = app.qt.call("testQuickLayout", json!({}));
        ensure!(
            layout["size"] == json!([width, height])
                && layout["controls_inside"] == true
                && layout["rows_without_overlap"] == true
                && layout["submit_button_full_height"] == true
                && layout["busy"] == (state == "busy")
                && layout["message"] == message,
            "A gyors chat elrendezése eltér ({name}). {layout}"
        );
        layout["state"] = json!(state);
        let expected = reference
            .get(layouts.len())
            .context("Hiányzik az elrendezési minta.")?;
        for (field, value) in expected {
            ensure!(
                &layout[field] == value,
                "A gyors chat eltér a 6.1-es előnézettől ({name}, {field})."
            );
        }
        layouts.push(layout);
        if let Some(dir) = &cli.preview {
            snapshot(app, dir, &format!("quick-chat-{name}.png"), true, false)?;
            if name == "compact" {
                snapshot(app, dir, "quick-chat-panel.png", true, true)?;
            }
        }
        if state == "empty" {
            click(app, "submit_button");
            ensure!(
                !app.busy()
                    && app.qt.call("testQuickLayout", json!({}))["message"]
                        == "Írj be legalább egy sort a gyors chat elküldéséhez."
            );
        }
        app.qt.flag("quick", false);
    }
    if let Some(dir) = &cli.preview {
        config::atomic_write(
            &std::path::absolute(dir.join("quick-chat-layouts.json"))?,
            &json!(layouts),
            false,
        )?;
    }
    ensure!(layouts.len() == reference.len());
    report["quickChatLayouts"] = json!(layouts.len());
    report["checks"]["quick_chat_geometry_matches_reference"] = json!(true);
    report["checks"]["quick_chat_layouts_and_busy_keys"] = json!(true);
    Ok(())
}
