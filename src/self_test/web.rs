//! Valódi Chromium oldal és Qt engedélyablak. A hálózati szűrő végig aktív.
use super::*;
const HOVER: &str = include_str!("../../tests/fixtures/hover.html");
const VOICE: &str = include_str!("../../tests/fixtures/voice.html");
fn page(app: &mut App<'_>, script: &str, main: bool) -> Result<Value> {
    ensure!(app.offline && app.isolated);
    let id = 2_000_000_001u32;
    ensure!(
        app.qt
            .call("testPage", json!({"id":id,"text":script,"value":main}))["ok"]
            == true
    );
    callback(app, id)
}
fn pause(app: &mut App<'_>, millis: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(millis) {
        app.step(10);
    }
}
fn foreign(app: &mut App<'_>, html: &str) -> Result<()> {
    app.stop_current();
    app.ready = false;
    app.loading = true;
    app.qt.call(
        "navigate",
        json!({"text":"https://foreign.invalid/","fixture":html}),
    );
    wait(app, 10, |a| {
        !a.loading && a.url == "https://foreign.invalid/"
    })?;
    ensure!(!app.ready && app.js("1", true) == 0);
    ensure!(page(app, "typeof window.__gptTranslatorDeliver", false)? == "undefined");
    // A lap a natív ellenőrzés után váltott címet. Közvetlenül a helyi
    // próbadokumentumban futtatjuk az előző címhez készült feltételt.
    let before_change = delivery::guarded(config::HOME, "window.probeRan = true; true").unwrap();
    ensure!(page(app, &before_change, false)?.is_null());
    ensure!(page(app, "typeof window.probeRan", false)? == "undefined");
    Ok(())
}
fn hover(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    load(app, HOVER)?;
    for test in 0..3 {
        if test == 1 {
            click(app, "menu_button");
            click(app, "close_drawer_button");
        } else if test == 2 {
            app.qt.flag("hide", true);
            wait(app, 2, |a| a.hidden)?;
            app.qt.flag("show", true);
            wait(app, 2, |a| !a.hidden)?;
        }
        pause(app, 100);
        for (x, y) in [(300, 300), (34, 64)] {
            app.qt.call("testPointer", json!({"x":x,"y":y}));
            pause(app, 100);
        }
        let state = page(app, "JSON.stringify(window.hoverSnapshot())", true)?;
        let s: Value =
            serde_json::from_str(state.as_str().context("Hiányzik az egérmutató állapota.")?)?;
        ensure!(
            s["pointer"]["trusted"] == true
                && s["pointer"]["type"] == "mouse"
                && s["pointerFine"] == true
                && s["hoverMedia"] == true
                && s["cssHover"] == true
                && s["cssTooltip"] == "block"
                && s["menu"] == "block",
            "A böngésző egérmutatója eltér ({test}) {s}"
        );
    }
    report["checks"]["desktop_pointer_hover_after_drawer_and_background"] = json!(true);
    Ok(())
}
fn media(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    let flags = std::env::var("QTWEBENGINE_CHROMIUM_FLAGS")?;
    ensure!(
        flags
            .split_whitespace()
            .any(|f| f == "--use-fake-device-for-media-stream")
            && !flags.contains("fake-ui")
    );
    for case in [
        "grant", "deny", "escape", "default", "close", "camera", "combined", "foreign", "navigate",
    ] {
        app.qt.call("testProfile", json!({}));
        let html = VOICE.replace(
            "{audio:true}",
            match case {
                "combined" => "{audio:true,video:true}",
                "camera" => "{video:true}",
                _ => "{audio:true}",
            },
        );
        if case == "foreign" {
            foreign(app, &html)?;
        } else {
            load(app, &html)?;
        }
        pause(app, 125);
        app.qt
            .call("testPointer", json!({"x":100,"y":50,"value":true}));
        let expect_dialog = matches!(
            case,
            "grant" | "deny" | "escape" | "default" | "close" | "navigate"
        );
        let start = Instant::now();
        let mut prompted = false;
        let mut last = Value::Null;
        while start.elapsed() < Duration::from_secs(8) {
            app.step(20);
            let info = app.qt.info();
            if info["dialog"] == true {
                ensure!(
                    expect_dialog && !prompted,
                    "Váratlan mikrofonengedély-kérés ({case})."
                );
                prompted = true;
                if case == "navigate" {
                    load(app, OLD)?;
                    ensure!(app.qt.info()["dialog"] == false && app.qt.info()["permissions"] == 0);
                    break;
                }
                let action = match case {
                    "grant" => "Engedélyezés",
                    "deny" => "Tiltás",
                    _ => case,
                };
                app.qt.call("testDialog", json!({"text":action}));
            }
            let state = page(app, "JSON.stringify(window.voiceResult)", true)?;
            last = serde_json::from_str(state.as_str().context("A hangpróba állapota hiányzik.")?)?;
            if last["state"] == "granted" || last["state"] == "denied" {
                break;
            }
        }
        ensure!(
            prompted == expect_dialog,
            "Eltérő mikrofonengedély-ablak ({case}) {last}"
        );
        if case != "navigate" {
            ensure!(
                last["trusted_click"] == true && last["secure_context"] == true,
                "Hibás mikrofonpróba ({case}) {last}"
            );
            if case == "grant" {
                ensure!(
                    last["state"] == "granted" && last["audio_tracks"] == 1,
                    "Nem indult el a szimulált hang ({last})."
                );
                app.qt.flag("hide", true);
                wait(app, 3, |a| a.hidden && a.qt.info()["visible"] == false)?;
                pause(app, 180);
                let state = app.qt.info();
                ensure!(
                    state["active"] == true && state["updates"] == false && state["refresh"] == 0,
                    "A rejtett lap hangállapota eltér. {state}"
                );
                page(
                    app,
                    "window.syntheticStream.getTracks().forEach(t=>t.stop()); true",
                    true,
                )?;
                wait(app, 7, |a| a.qt.info()["frozen"] == true)?;
                app.qt.flag("show", true);
                wait(app, 3, |a| !a.hidden && a.qt.info()["active"] == true)?;
                report["checks"]["hidden_audio_keeps_lifecycle_active_until_stopped"] = json!(true);
            } else {
                ensure!(
                    last["state"] == "denied" && last["audio_tracks"] == 0,
                    "Váratlan eszközengedély ({case}) {last}"
                );
            }
        }
        ensure!(app.qt.info()["permissions"] == 0 && app.qt.info()["dialog"] == false);
        report["checks"][format!("media_{case}")] = json!(true);
    }
    Ok(())
}
pub(super) fn exercise(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    ensure!(app.offline && app.isolated);
    hover(app, report)?;
    media(app, report)?;
    let other = delivery::guarded("https://chat.openai.com", "42").unwrap();
    ensure!(page(app, &other, false)?.is_null() && eval(app, "42")? == 42);
    report["checks"]["origin_rechecked_inside_loaded_document"] = json!(true);
    suite(app, report)
}

use crate::delivery::{Job, Kind};
use serde::Deserialize;
use std::collections::BTreeMap;
#[derive(Deserialize)]
struct Fixtures {
    image: String,
    templates: BTreeMap<String, Vec<String>>,
    scenes: Vec<Scene>,
}
#[derive(Deserialize)]
struct Scene {
    group: String,
    name: String,
    template: String,
    sha256: String,
    #[serde(default)]
    edits: Vec<Edit>,
    requests: Vec<Request>,
}
#[derive(Deserialize)]
struct Edit {
    line: usize,
    remove: usize,
    insert: Vec<String>,
}
#[derive(Deserialize)]
struct Request {
    input: serde_json::Map<String, Value>,
    response: Option<serde_json::Map<String, Value>>,
    error: Option<String>,
    page: BTreeMap<String, String>,
}
impl Fixtures {
    fn read() -> Result<Self> {
        Ok(serde_json::from_str(include_str!(
            "../../tests/fixtures/web.json"
        ))?)
    }
    fn html(&self, scene: &Scene) -> Result<String> {
        let mut lines = self.templates[&scene.template].clone();
        for edit in scene.edits.iter().rev() {
            lines.splice(
                edit.line..edit.line + edit.remove,
                edit.insert.iter().cloned(),
            );
        }
        let html = lines.concat();
        ensure!(
            config::hash(html.as_bytes()) == scene.sha256,
            "A böngészőminta eltér a 6.1-ben mért példánytól."
        );
        Ok(html)
    }
}
fn request(app: &mut App<'_>, case: &Request, image: &str) -> Result<()> {
    let prompt = case
        .input
        .get("prompt")
        .and_then(Value::as_str)
        .unwrap_or("");
    let has_image = case.input.contains_key("imageDataUrl");
    let submit = case.input.get("autoSubmit") != Some(&Value::Bool(false));
    let kind = if !submit {
        Kind::Prompt
    } else if has_image {
        Kind::Image
    } else {
        Kind::Quick
    };
    let mut job = Job::new(kind, prompt.to_owned(), String::new(), &app.settings);
    job.timeout = 1000;
    job.copy = case.input.get("copyResponseToClipboard") != Some(&Value::Bool(false));
    if let Some(id) = case.input.get("deliveryCallId").and_then(Value::as_str) {
        job.id = id.to_owned();
    }
    let mut payload = job.payload();
    payload["responseTimeoutMs"] = json!(3000);
    for (name, value) in &case.input {
        payload[name] = if value == "$image" {
            json!(image)
        } else {
            value.clone()
        };
    }
    if submit {
        app.invalidate(&job.id, kind.name())?;
    }
    app.begin(job);
    ensure!(app.ready);
    // A tesztek rövidebb válaszidőt és külön csatolmánynevet használnak.
    // Az indító függvény, a visszaolvasás és az eredménykezelés az alkalmazásé.
    let script = Job::script(&payload);
    ensure!(eval(app, &script)? == true);
    let d = app.current.as_mut().unwrap();
    d.launched = true;
    d.until = Instant::now() + Duration::from_secs(110);
    wait(app, 115, |a| !a.busy())?;
    let actual = app
        .offline_result
        .as_ref()
        .context("Nincs eredmény a böngészőtől.")?;
    if let Some(expected) = &case.response {
        for (key, value) in expected {
            ensure!(
                actual[key] == *value,
                "Eltérő válaszmező ({key}) {} / {value}",
                actual[key]
            );
        }
        if submit {
            ensure!(
                app.translation.text == actual["assistantResponseText"]
                    && app.store.text() == app.translation.text,
                "A fordítás tárolása eltér."
            );
        }
    } else {
        let error = case.error.as_deref().context("A régi válasz hiányzik.")?;
        ensure!(
            actual["ok"] == false && app.last_error == error,
            "A hibajelzés eltér. {error} / {}",
            app.last_error
        );
        ensure!(
            app.translation.text.is_empty() && app.store.text().is_empty(),
            "Régi fordítás maradt a tárolóban."
        );
    }
    let dom = dataset(app)?;
    for (k, v) in &case.page {
        ensure!(
            dom[k] == v.replace("$image", image),
            "A lap állapota eltér ({k})."
        );
    }
    app.stop_current();
    Ok(())
}
fn cancel(app: &mut App<'_>, image: &str) -> Result<()> {
    let mut job = Job::new(
        Kind::Image,
        String::new(),
        image.split_once(',').unwrap().1.to_owned(),
        &app.settings,
    );
    job.id = "chromium-cancel".into();
    app.invalidate(&job.id, "image")?;
    app.begin(job);
    wait(app, 6, |a| a.current.as_ref().is_some_and(|d| d.launched))?;
    let start = Instant::now();
    loop {
        if eval(app,"(window.__gptTranslatorDiagnostics?.['chromium-cancel-diagnostics']||[]).some(e=>e.event==='response_wait_started')")?==true{break;}
        ensure!(
            start.elapsed() < Duration::from_secs(6),
            "Nem indult el a válaszfigyelés."
        );
        app.step(20);
    }
    app.stop_current();
    pause(app, 180);
    ensure!(
        eval(
            app,
            "window.__gptTranslatorComposerAutoRecovery.suspendedCount"
        )? == 0
    );
    ensure!(
        eval(
            app,
            "Object.keys(window.__gptTranslatorAssistantResponseFollowUps||{}).length"
        )? == 0
    );
    ensure!(dataset(app)?["submitCount"] == "1" && app.translation.text.is_empty());
    Ok(())
}
fn replay(app: &mut App<'_>, tests: &Fixtures, scene: &Scene) -> Result<()> {
    let html = tests.html(scene)?;
    if scene.name.starts_with("untrusted_") {
        return foreign(app, &html);
    }
    load(app, &html)?;
    if scene.name.starts_with("fixture_network_") {
        let blocked = app.qt.info()["blocked"].as_i64().unwrap();
        page(
            app,
            "fetch('https://offline-probe.invalid/blocked').catch(()=>{}); true",
            true,
        )?;
        return wait(app, 3, |a| a.qt.info()["blocked"] == blocked + 1);
    }
    if scene.name.starts_with("isolated_") {
        page(app,"window.__gptTranslatorDeliver=()=>{throw new Error('page override');};window.__gptTranslatorDeliverVersion='page';",true)?;
    }
    if scene.name.starts_with("native_cancellation_") {
        cancel(app, &tests.image)?;
    }
    for case in &scene.requests {
        request(app, case, &tests.image)?;
        if scene.name.starts_with("contenteditable_") {
            let text = eval(
                app,
                r#"Array.from(document.querySelector('#prompt-textarea').children,p=>p.textContent).join('\n')"#,
            )?;
            ensure!(text == case.input["prompt"]);
            ensure!(
                eval(
                    app,
                    "document.querySelectorAll('#prompt-textarea img').length"
                )? == 0
            );
        }
        if scene.name.starts_with("isolated_") {
            ensure!(page(app, "window.__gptTranslatorDeliverVersion", true)? == "page");
            ensure!(dataset(app)?["submittedText"] == case.input["prompt"]);
        }
    }
    Ok(())
}
fn suite(app: &mut App<'_>, report: &mut Value) -> Result<()> {
    let tests = Fixtures::read()?;
    let (mut normal, mut negative, mut recovery) = (0, 0, 0);
    for (i, scene) in tests.scenes.iter().enumerate() {
        let label = format!("{} / {}", i + 1, scene.name);
        report["scenario"] = json!(label);
        eprintln!("{label}");
        replay(app, &tests, scene).with_context(|| label.clone())?;
        if scene.group == "recovery" {
            recovery += 1;
        }
        for r in &scene.requests {
            if r.error.is_some() {
                negative += 1;
            } else {
                normal += 1;
            }
        }
    }
    report.as_object_mut().unwrap().remove("scenario");
    ensure!(app.qt.info()["blocked"] == 1, "Váratlan külső kérés.");
    report["webEngine"] = json!({"scenes":tests.scenes.len(),"success":normal,"expectedFailures":negative,
        "imageRecovery":recovery,"blockedNetworkProbes":1});
    report["checks"]["webengine_reference_requests_and_expected_errors"] = json!(true);
    report["checks"]["same_image_retry_limit_and_single_submission"] = json!(true);
    report["checks"]["native_cancellation_releases_chromium"] = json!(true);
    report["checks"]["main_world_isolation_and_plain_text"] = json!(true);
    report["checks"]["foreign_page_and_network_interception"] = json!(true);
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture_content_matches_recording() {
        let cases = Fixtures::read().unwrap();
        assert_eq!(cases.scenes.len(), 50);
        assert_eq!(
            cases.scenes.iter().map(|s| s.requests.len()).sum::<usize>(),
            55
        );
        for case in &cases.scenes {
            cases.html(case).unwrap();
        }
    }
}
