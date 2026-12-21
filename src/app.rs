use crate::{
    config::{self, Settings, Store, HOME},
    delivery::{self, Capture, Delivery, Job, Kind, Lifecycle, Translation},
    input::{self, Action, Binding, Event, Hooks, Typing},
    log::{Log, Resources},
    ocr::{Response, Worker},
    runtime::Qt,
    ui,
};
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    System::Diagnostics::Debug::MessageBeep, UI::WindowsAndMessaging::MB_ICONASTERISK,
};

const BUSY: &str = "Már fut egy másik ChatGPT művelet, várd meg amíg befejeződik.";
const TIMEOUT: &str = "A ChatGPT válasza nem érkezett meg időben.";
fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn str_field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
fn parsed(v: &Value) -> Option<Value> {
    serde_json::from_str(v.as_str()?).ok()
}

pub struct App<'a> {
    pub qt: &'a Qt,
    log: &'a Log,
    pub store: Store,
    pub settings: Settings,
    pub isolated: bool,
    pub offline: bool,
    pub hooks: Hooks,
    editor: String,
    typing: Option<Typing>,
    quick_after: Option<Instant>,
    deferred: VecDeque<Event>,
    pub capture: Capture,
    pub translation: Translation,
    worker: Worker,
    ocr: Option<(String, Instant)>,
    pub current: Option<Delivery>,
    pub url: String,
    pub loading: bool,
    pub ready: bool,
    opening: bool,
    injection: Option<(u32, Instant)>,
    sequence: u32,
    load_started: Instant,
    pub hidden: bool,
    last_view: Option<Lifecycle>,
    pub drawer: bool,
    permissions: HashMap<u64, String>,
    pub quit: bool,
    pub restart: bool,
    tray_notice: bool,
    resources: Resources,
    diagnostics: Instant,
    awake: Instant,
    pub last_error: String,
    pub offline_result: Option<Value>,
}
impl<'a> App<'a> {
    pub fn new(
        qt: &'a Qt,
        log: &'a Log,
        store: Store,
        runtime: &Path,
        isolated: bool,
        offline: bool,
    ) -> Result<Self> {
        let settings = store.settings();
        let now = Instant::now();
        let text = store.text().to_owned();
        let worker = Worker::new(store.root.join("ocr"), runtime.join("data"), !isolated)?;
        qt.call(
            "init",
            json!({"browser":store.root.join("browser"),"isolated":isolated,"offline":offline}),
        );
        ui::fill(qt, &settings);
        qt.call(
            "status",
            json!({"text":"Indulásra kész.","last":store.status()}),
        );
        let mut app = Self {
            qt,
            log,
            store,
            settings,
            isolated,
            offline,
            hooks: Hooks::default(),
            editor: String::new(),
            typing: None,
            quick_after: None,
            deferred: VecDeque::new(),
            capture: Capture::default(),
            translation: Translation {
                text,
                ..Default::default()
            },
            worker,
            ocr: None,
            current: None,
            url: String::new(),
            loading: false,
            ready: false,
            opening: false,
            injection: None,
            sequence: 0,
            load_started: now,
            hidden: false,
            last_view: None,
            drawer: false,
            permissions: HashMap::new(),
            quit: false,
            restart: false,
            tray_notice: false,
            resources: Resources::default(),
            diagnostics: now,
            awake: now,
            last_error: String::new(),
            offline_result: None,
        };
        qt.flag("show", true);
        if !isolated {
            ui::theme(&qt.info());
            ui::awake(app.settings.monitoring_enabled);
            let errors = app.configure_hotkeys();
            if !errors.is_empty() {
                app.status(&errors.join(" "));
            }
        }
        app.sync_view(true);
        if !offline {
            app.navigate(None);
        }
        log.event("window.created","",json!({"monitoring_enabled":app.settings.monitoring_enabled,
            "ocr_enabled":app.settings.ocr_text_from_clipboard_image,"gpu_enabled":app.settings.webview_gpu_acceleration_enabled,
            "game_mode_enabled":app.settings.game_mode_enabled,"background":app.settings.keep_chatgpt_in_background}));
        Ok(app)
    }
    fn status(&self, text: &str) {
        self.qt.call("status", json!({"text":text}));
    }
    fn configure_hotkeys(&mut self) -> Vec<String> {
        self.log.event("hotkey.registration_started", "", json!({}));
        let errors = self.hooks.configure(&self.settings);
        self.log.record(
            if errors.is_empty() { "INFO" } else { "WARNING" },
            "hotkey.registration_completed",
            "",
            json!({"active":self.hooks.active(),
            "error_count":errors.len(),"code":self.hooks.last_error}),
        );
        errors
    }
    fn save_status(&mut self, text: &str) {
        if self.store.set_status(text).is_err() {
            self.log
                .record("ERROR", "settings.save_failed", "", json!({}));
        }
        self.qt
            .call("status", json!({"text":text,"last":self.store.status()}));
    }
    fn error(&mut self, message: &str) {
        self.last_error = message.to_owned();
        self.save_status(message);
    }
    fn page_error(&mut self, message: &str) {
        let manual = self.opening
            || self
                .current
                .as_ref()
                .is_some_and(|d| d.job.kind == Kind::Prompt);
        self.opening = false;
        self.injection = None;
        self.ready = false;
        if self.current.is_some() {
            self.stop_current();
            self.overlay("", false);
        }
        self.error(message);
        if manual {
            self.qt.call("message", json!({"text":message}));
        }
    }
    fn save(&mut self, defaults: bool) -> Result<()> {
        let next = if defaults {
            Settings::default()
        } else {
            ui::read(self.qt, &self.settings)
        };
        let restart = self.store.settings().restart_for(&next);
        self.store.set("settings", json!(next)).inspect_err(|_| {
            self.log
                .record("ERROR", "settings.save_failed", "", json!({}));
        })?;
        self.settings = next;
        if defaults {
            ui::fill(self.qt, &self.settings);
        }
        self.cancel_arm();
        self.quick_after = None;
        self.deferred.clear();
        let mut message = if defaults {
            "Az alapértékek vissza lettek állítva."
        } else {
            "Beállítások elmentve."
        }
        .to_owned();
        if !self.isolated {
            for error in self.configure_hotkeys() {
                message.push(' ');
                message.push_str(&error);
            }
            ui::awake(self.settings.monitoring_enabled);
            if restart {
                self.restart = true;
                self.quit = true;
                message.push_str(" A program újraindul.");
            }
        }
        self.log.event(if defaults{"settings.defaults_restored"}else{"settings.saved"},"",json!({
            "monitoring_enabled":self.settings.monitoring_enabled,"ocr_enabled":self.settings.ocr_text_from_clipboard_image,
            "gpu_enabled":self.settings.webview_gpu_acceleration_enabled,"nvidia_fix_enabled":self.settings.nvidia_mouse_lag_fix_enabled,
            "game_mode_enabled":self.settings.game_mode_enabled,"background":self.settings.keep_chatgpt_in_background}));
        self.status(&message);
        Ok(())
    }
    pub fn busy(&self) -> bool {
        self.ocr.is_some()
            || (self.opening && (self.loading || self.injection.is_some()))
            || self.current.as_ref().is_some_and(|d| d.follow.is_none())
    }
    pub fn sync_view(&mut self, force: bool) {
        let active = self.loading
            || self.current.is_some()
            || self.ocr.is_some()
            || self.injection.is_some();
        let v = delivery::lifecycle(self.hidden, active, &self.settings);
        if !force && self.last_view == Some(v) {
            return;
        }
        self.qt.call(
            "lifecycle",
            json!({"host":v.host,"visible":v.visible,"interval":v.interval}),
        );
        if self.last_view != Some(v) {
            self.log.event(
                "browser.lifecycle_changed",
                "",
                json!({"active":v.visible,"background":v.host,"interval_ms":v.interval}),
            );
            self.last_view = Some(v);
        }
    }
    pub fn navigate(&mut self, fixture: Option<&str>) {
        if self.busy() {
            self.status(BUSY);
            return;
        }
        self.stop_current();
        self.ready = false;
        self.loading = true;
        self.load_started = Instant::now();
        self.sync_view(false);
        if self.offline && fixture.is_none() {
            self.loading = false;
            return;
        }
        self.qt.call("navigate",json!({"text":HOME,"value":fixture.is_none()&&delivery::origin(&self.url).is_some(),"fixture":fixture}));
    }
    fn show_drawer(&mut self, on: bool) {
        self.drawer = on;
        self.qt.flag("drawer", on);
    }
    fn show(&self) {
        self.qt.flag("show", true);
    }
    pub(crate) fn overlay(&self, text: &str, loading: bool) {
        if text.is_empty() || self.hidden {
            let result=self.qt.call("overlay",json!({"text":text.trim(),"ms":if loading{0}else{self.settings.overlay_duration_seconds*1000},
                "opacity":self.settings.overlay_opacity_percent}));
            if !self.isolated {
                ui::raise_overlay(&result);
            }
        }
    }
    pub fn js(&mut self, script: &str, reply: bool) -> u32 {
        let Some(guarded) = delivery::guarded(&self.url, script) else {
            return 0;
        };
        self.sequence = self.sequence % 2_000_000_000 + 1;
        let number = if reply { self.sequence } else { 0 };
        if self
            .qt
            .call("js", json!({"id":number,"text":guarded,"url":self.url}))["ok"]
            != true
        {
            return 0;
        }
        self.sequence
    }
    fn inject(&mut self) {
        if self.loading || self.injection.is_some() || delivery::origin(&self.url).is_none() {
            return;
        }
        let key = self.js(&delivery::install(), true);
        if key == 0 {
            self.page_error("A ChatGPT oldal címe időközben megváltozott.");
            return;
        }
        self.injection = Some((key, Instant::now() + ms(10000)));
        self.log.event(
            "browser.automation_injected",
            "",
            json!({"source":"application_world"}),
        );
    }
    pub fn stop_current(&mut self) {
        if let Some(d) = self.current.take() {
            if d.launched {
                self.js(&d.cleanup(d.follow.is_none(), false), false);
            }
            self.log.event(
                if d.follow.is_some() {
                    "response.followup_stopped"
                } else {
                    "delivery.cancelled"
                },
                &d.job.id,
                json!({}),
            );
        }
    }
    pub(crate) fn invalidate(&mut self, key: &str, kind: &str) -> Result<()> {
        self.translation.invalidate(key);
        self.hooks.revision(self.translation.revision);
        if self.current.as_ref().is_some_and(|d| d.follow.is_some()) {
            self.stop_current();
        }
        self.store.set("lastTranslatedText", json!(""))?;
        self.log.event(
            "translation.previous_result_invalidated",
            key,
            json!({"kind":kind}),
        );
        Ok(())
    }
    fn finish(&mut self, d: &mut Delivery, text: &str) -> Result<()> {
        if d.job.kind == Kind::Prompt || !self.translation.finish(&d.job.id, text) {
            return Ok(());
        }
        self.hooks.revision(self.translation.revision);
        self.store.set("lastTranslatedText", json!(text))?;
        if d.job.copy && (!self.isolated || self.offline) {
            self.qt.call("copy", json!({"text":text}));
        }
        self.overlay(text, false);
        if !d.notified && !self.isolated {
            unsafe {
                MessageBeep(MB_ICONASTERISK);
            }
        }
        d.notified = true;
        self.log.event("translation.result_saved",&d.job.id,json!({"text_length":text.chars().count(),"changed_count":1,"copy_response":d.job.copy}));
        if d.follow.is_some() {
            self.last_error.clear();
            self.save_status("A legújabb fordítás megérkezett és memóriába mentve.");
        }
        Ok(())
    }
    pub fn arm(&mut self) {
        let key = self.capture.arm(Instant::now());
        self.qt.flag("arm", true);
        self.log
            .event("capture.armed", &key, json!({"timeout_ms":45000}));
    }
    fn cancel_arm(&mut self) {
        self.capture.cancel();
        self.qt.flag("arm", false);
    }
    pub fn image(&mut self, png: String) -> Result<()> {
        self.settings = ui::read(self.qt, &self.settings);
        let active = self.settings.monitoring_enabled && self.settings.screen_clip_hotkey_enabled;
        let bytes = png.len() * 3 / 4;
        ensure!(
            bytes <= 20 * 1024 * 1024 + 2,
            "A vágólap PNG képe túl nagy."
        );
        match self.capture.accept(Instant::now(), png, active) {
            Ok(Some(key)) => {
                self.invalidate(&key, "image")?;
                self.log.event(
                    "capture.accepted",
                    &key,
                    json!({"image_bytes":bytes,"pending_count":self.capture.count()}),
                );
            }
            Err(msg) => {
                self.log.record(
                    "WARNING",
                    "capture.queue_full",
                    "",
                    json!({"pending_count":self.capture.count()}),
                );
                self.error(msg);
            }
            _ => {}
        }
        Ok(())
    }
    fn next_image(&mut self, now: Instant) -> Result<()> {
        if self.busy() {
            return Ok(());
        }
        let Some((id, png)) = self.capture.take(now) else {
            return Ok(());
        };
        self.settings = ui::read(self.qt, &self.settings);
        if !self.settings.monitoring_enabled {
            self.save_status("A figyelés ki van kapcsolva, ezért a kép kihagyva.");
            return Ok(());
        }
        self.log.event(
            "capture.dequeued",
            &id,
            json!({"pending_count":self.capture.count()}),
        );
        self.save_status("Új kép érkezett a vágólapra.");
        self.overlay("Betöltés...", true);
        if self.settings.ocr_text_from_clipboard_image {
            self.status("Szöveg kiolvasása képről folyamatban.");
            let bytes = STANDARD.decode(&png)?;
            self.log.event(
                "ocr.started",
                &id,
                json!({"image_bytes":bytes.len(),"count":5}),
            );
            self.worker.request(id.clone(), bytes)?;
            self.ocr = Some((id, now));
        } else {
            let mut job = Job::new(Kind::Image, String::new(), png, &self.settings);
            job.id = id;
            self.begin(job);
        }
        Ok(())
    }
    fn ocr_events(&mut self) {
        loop {
            let message = match self.worker.receive.try_recv() {
                Ok(message) => message,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if self.ocr.take().is_some() {
                        self.overlay("", false);
                        self.error("Az OCR háttérszála leállt.");
                    }
                    break;
                }
            };
            match message {
                Response::Model(id, event, attempt) => self.log.record(
                    if event.ends_with("_failed") {
                        "ERROR"
                    } else {
                        "INFO"
                    },
                    event,
                    &id,
                    json!({"engine":"rapidocr","attempt":attempt}),
                ),
                Response::Engine(id, event, elapsed) => self.log.record(
                    if event.ends_with("_failed") {
                        "ERROR"
                    } else {
                        "INFO"
                    },
                    event,
                    &id,
                    json!({"engine":"rapidocr","duration_ms":elapsed,
                        "intra_threads":1,"inter_threads":1}),
                ),
                Response::Progress(id, stage, count, elapsed) => self.log.event(
                    "ocr.variant_completed",
                    &id,
                    json!({"stage":stage,"count":count,"duration_ms":elapsed}),
                ),
                Response::Done(id, result) => {
                    let Some((_, at)) = self.ocr.take() else {
                        continue;
                    };
                    self.log.event(
                        "ocr.finished",
                        &id,
                        json!({"duration_ms":at.elapsed().as_millis(),"success":result.is_ok()}),
                    );
                    match result {
                        Ok(readings) => {
                            let mut job = Job::new(
                                Kind::Ocr,
                                delivery::candidates(&readings),
                                String::new(),
                                &self.settings,
                            );
                            job.id = id;
                            self.begin(job);
                        }
                        Err(e) => {
                            self.log.record("ERROR", "ocr.failed", &id, json!({}));
                            self.overlay("", false);
                            self.error(&format!("A szöveg kiolvasása sikertelen. {e}"));
                        }
                    }
                }
            }
        }
    }
    pub fn quick(&mut self, text: &str) -> Result<()> {
        self.settings = ui::read(self.qt, &self.settings);
        let reason = if text.trim().is_empty() {
            Some("Írj be legalább egy sort a gyors chat elküldéséhez.")
        } else if !self.settings.monitoring_enabled {
            Some("A program nincs aktív állapotban, ezért a gyors chat nem küldhető el.")
        } else if self.busy() {
            Some(BUSY)
        } else {
            None
        };
        if let Some(msg) = reason {
            self.qt.call("error", json!({"text":msg}));
            self.status(msg);
            return Ok(());
        }
        let job = Job::new(
            Kind::Quick,
            delivery::quick(text),
            String::new(),
            &self.settings,
        );
        self.invalidate(&job.id, "quick_chat")?;
        self.qt.flag("quick", false);
        self.save_status("A gyors chat szöveg elküldése folyamatban.");
        self.overlay("Betöltés...", true);
        self.begin(job);
        Ok(())
    }
    fn manual(&mut self) {
        if self.busy() {
            self.status(BUSY);
            return;
        }
        self.settings = ui::read(self.qt, &self.settings);
        self.status("Prompt küldése folyamatban.");
        self.begin(Job::new(
            Kind::Prompt,
            self.settings.prompt_template.trim().to_owned(),
            String::new(),
            &self.settings,
        ));
    }
    pub(crate) fn begin(&mut self, job: Job) {
        self.stop_current();
        self.last_error.clear();
        self.offline_result = None;
        self.log.event(
            "translation.started",
            &job.id,
            json!({"kind":job.kind.name(),"text_length":job.text.chars().count()}),
        );
        if !self.loading && delivery::origin(&self.url).is_none() && !self.offline {
            self.navigate(None);
        }
        self.current = Some(Delivery::new(job));
        self.sync_view(false);
        if !self.ready {
            self.inject();
        }
    }

    fn advance_delivery(&mut self, now: Instant) {
        let Some(mut d) = self.current.take() else {
            return;
        };
        if d.close_due(now) {
            if d.launched {
                self.js(&d.cleanup(d.follow.is_none(), false), false);
            }
            if d.follow.is_none() {
                self.log.record(
                    "ERROR",
                    "delivery.timeout",
                    &d.job.id,
                    json!({"duration_ms":d.started.elapsed().as_millis()}),
                );
                self.overlay("", false);
                self.error("A ChatGPT oldaloldali művelete nem fejeződött be időben.");
            } else {
                self.log
                    .event("response.followup_stopped", &d.job.id, json!({}));
            }
            return;
        }
        if self.loading || !self.ready {
            self.current = Some(d);
            return;
        }
        if !d.launched {
            d.until = now + ms(d.job.budget_ms());
            self.log.event("delivery.started",&d.job.id,json!({"has_image":d.job.kind==Kind::Image,"text_length":d.job.text.chars().count(),"timeout_ms":d.job.budget_ms()}));
            if self.js(&d.job.launch(), false) == 0 {
                self.current = Some(d);
                self.page_error("A ChatGPT oldal címe időközben megváltozott.");
                return;
            }
            d.job.png.clear();
            d.job.text.clear();
            d.launched = true;
            d.next = now + ms(20);
        } else if now >= d.next {
            if d.polling.is_some_and(|(_, until)| now >= until) {
                d.polling = None;
                if let Some(f) = &mut d.follow {
                    f.errors += 1;
                }
                self.log.record(
                    "WARNING",
                    "delivery.poll_retry",
                    &d.job.id,
                    json!({"reason":"javascript_timeout"}),
                );
                if d.follow.as_ref().is_some_and(|f| f.errors >= 5) {
                    self.js(&d.cleanup(false, false), false);
                    self.log.event(
                        "response.followup_stopped",
                        &d.job.id,
                        json!({"error_count":5}),
                    );
                    return;
                }
            }
            if d.polling.is_none() {
                let id = self.js(&d.query(), true);
                d.polling = Some((id, now + ms(if d.follow.is_some() { 3000 } else { 5000 })));
            }
        }
        self.current = Some(d);
    }
    fn script_response(&mut self, id: u32, data: &Value) -> Result<()> {
        if self.injection.is_some_and(|(key, _)| key == id) {
            self.injection = None;
            self.ready = *data == true && delivery::origin(&self.url).is_some();
            if !self.ready {
                self.page_error("Nem sikerült betölteni az oldalautomatizálást.");
            } else {
                self.opening = false;
                if !self.busy() {
                    self.status("A ChatGPT oldal betöltve.");
                }
            }
            return Ok(());
        }
        let Some(mut d) = self.current.take() else {
            return Ok(());
        };
        if !d.polling.is_some_and(|(key, _)| key == id) {
            self.current = Some(d);
            return Ok(());
        }
        let now = Instant::now();
        d.polling = None;
        d.next = now + ms(if d.follow.is_some() { 180 } else { 20 });
        let state = parsed(data).unwrap_or_default();
        self.log
            .page(&state["diagnostics"], &d.job.id, &mut d.diagnostic_seq);
        let mut done = false;
        if let Some(progress) = parsed(&state["progress"]) {
            let before = d.progress_seq;
            if let Some(text) = d.progress(&progress, now) {
                self.finish(&mut d, text)?;
            }
            done = progress["done"] == true && d.progress_seq > before;
        }
        if d.follow.as_ref().is_some_and(|f| f.draining || done) {
            self.js(&d.cleanup(false, false), false);
            self.log.event(
                "response.followup_stopped",
                &d.job.id,
                json!({"has_response":d.notified}),
            );
            return Ok(());
        }
        let Some(result) = parsed(&state["result"]).filter(|v| v.is_object() && d.follow.is_none())
        else {
            self.current = Some(d);
            return Ok(());
        };
        if self.offline {
            self.offline_result = Some(result.clone());
        }
        let follow = str_field(&result, "followUpProgressCallId").trim();
        let keep =
            !follow.is_empty() && d.job.kind != Kind::Prompt && d.job.id == self.translation.latest;
        self.js(&d.cleanup(false, keep), false);
        if let Some(text) = delivery::result_text(&result) {
            self.finish(&mut d, text)?;
        }
        let ok = result["ok"] != false;
        let elapsed = d.started.elapsed().as_millis();
        self.log.record(if ok{"INFO"}else{"ERROR"},if ok{"delivery.completed"}else{"delivery.failed"},&d.job.id,
            json!({"duration_ms":elapsed,"response_pending":result["responsePending"]==true,"followup":keep}));
        if !ok {
            self.overlay("", false);
            let error = str_field(&result, "error");
            self.error(if result["responsePending"] == true {
                TIMEOUT
            } else if error.is_empty() {
                "Az oldaloldali művelet hibával tért vissza."
            } else {
                error
            });
            if d.job.kind == Kind::Prompt && !self.offline {
                self.qt.call("message", json!({"text":self.last_error}));
            }
        } else if d.job.kind == Kind::Prompt {
            self.save_status("A kézi prompt elküldve a ChatGPT-nek.");
            self.status("A prompt elküldve.");
        } else if d.job.id == self.translation.latest {
            if d.notified && d.job.copy {
                let prefix = if d.job.kind == Kind::Quick {
                    "A gyors chat fordítása"
                } else {
                    "A fordítás"
                };
                self.save_status(&format!(
                    "{prefix} a vágólapra másolva és memóriába mentve. Gyorsbillentyű: {}",
                    input::display(&self.settings.type_out_hotkey)
                ));
            } else if d.notified {
                self.save_status(if d.job.kind == Kind::Ocr {
                    "A képről kiolvasott szöveg elküldve a ChatGPT-nek."
                } else {
                    "A kép elküldve a ChatGPT-nek."
                });
            } else {
                self.overlay("", false);
                self.save_status(match d.job.kind{
                    Kind::Quick=>"A gyors chat üzenet elküldve, de a ChatGPT válasza nem lett kiolvasható.",
                    Kind::Ocr=>"A képről kiolvasott szöveg elküldve, de a ChatGPT válasza nem lett kiolvasható.",
                    _=>"A kép elküldve, de a ChatGPT válasza nem lett kiolvasható.",
                });
            }
        }
        self.log.event("translation.finished",&d.job.id,json!({"success":d.notified||d.job.kind==Kind::Prompt&&ok,"kind":d.job.kind.name(),"duration_ms":elapsed}));
        if keep {
            d.follow_up(follow, now);
            self.log.event(
                "response.followup_started",
                &d.job.id,
                json!({"response_pending":!d.notified}),
            );
            self.current = Some(d);
        }
        Ok(())
    }
    pub(crate) fn handle_input(&mut self, event: Event, desktop: &mut impl input::Desktop) {
        match event {
            Event::Cancel => self.cancel_arm(),
            Event::MaskFailed => {
                self.status("A Windows nem engedte az Alt/Win menüaktiválásának maszkolását.")
            }
            Event::Record(field, key) => {
                if field == self.editor {
                    ui::binding(self.qt, &field, &key.label(false));
                }
            }
            Event::Trigger {
                action,
                generation,
                target,
                revision,
            } => {
                if self.quit || generation != self.hooks.generation() || !self.editor.is_empty() {
                    return;
                }
                if action == Action::Type && revision != self.translation.revision {
                    self.log.event(
                        "typing.rejected",
                        &self.translation.latest,
                        json!({"reason":"obsolete_translation"}),
                    );
                    self.status("A fordítás megváltozott a gyorsgomb lenyomása óta. Nyomd meg újra a gyorsgombot.");
                    return;
                }
                if self.typing.is_some() || self.quick_after.is_some() {
                    if action != Action::Type && self.deferred.len() < 4 {
                        self.deferred.push_back(event);
                    }
                    return;
                }
                self.log.event(
                    "hotkey.triggered",
                    &self.translation.latest,
                    json!({"action":action.name(),"generation":generation}),
                );
                match action {
                    Action::Clip => {
                        self.settings = ui::read(self.qt, &self.settings);
                        if !self.settings.monitoring_enabled
                            || !self.settings.screen_clip_hotkey_enabled
                        {
                            self.cancel_arm();
                            self.status(
                                "A program vagy a képkivágási gyorsbillentyű ki van kapcsolva.",
                            );
                            return;
                        }
                        self.arm();
                        if !desktop.open_snip() {
                            self.cancel_arm();
                            self.error("A képkivágó nem indítható el.");
                        } else {
                            self.status(&format!(
                                "A Windows képkivágó megnyitva: {}",
                                input::display(&self.settings.screen_clip_hotkey)
                            ));
                        }
                    }
                    Action::Type => {
                        match Typing::new(target, revision, generation, &self.translation.text) {
                            Ok(t) => {
                                self.log.event(
                                    "typing.started",
                                    &self.translation.latest,
                                    json!({"text_length":self.translation.text.chars().count()}),
                                );
                                self.typing = Some(t);
                            }
                            Err(e) => {
                                self.log.record(
                                    "WARNING",
                                    "typing.rejected",
                                    &self.translation.latest,
                                    json!({}),
                                );
                                self.status(&e.to_string());
                            }
                        }
                    }
                    Action::Quick => {
                        if self.busy() {
                            self.status(BUSY);
                            return;
                        }
                        self.quick_after = Some(Instant::now() + ms(1200));
                    }
                }
            }
        }
    }
    pub(crate) fn tick_input(&mut self, now: Instant, desktop: &mut impl input::Desktop) {
        if self.quit {
            return;
        }
        if let Some(mut t) = self.typing.take() {
            match t.tick(
                now,
                self.translation.revision,
                self.hooks.generation(),
                &self.translation.latest,
                desktop,
            ) {
                Ok(false) => self.typing = Some(t),
                Ok(true) => {
                    self.log.event(
                        "typing.completed",
                        &self.translation.latest,
                        json!({"text_length":self.translation.text.chars().count()}),
                    );
                    self.status(&format!(
                        "A mentett fordítás begépelve: {}",
                        input::display(&self.settings.type_out_hotkey)
                    ));
                }
                Err(e) => {
                    self.log.record(
                        "WARNING",
                        "typing.cancelled",
                        &self.translation.latest,
                        json!({}),
                    );
                    self.status(&e.to_string());
                }
            }
        }
        if self
            .quick_after
            .is_some_and(|end| desktop.modifiers() == 0 || now >= end)
        {
            self.quick_after = None;
            let open = self.qt.info()["quick"] != true;
            self.overlay("", false);
            let result = self.qt.call("quick", json!({"value":open}));
            if open {
                desktop.activate(result["hwnd"].as_u64().unwrap_or_default() as usize);
                self.status(&format!(
                    "A gyors chat overlay megnyitva: {}",
                    input::display(&self.settings.quick_chat_hotkey)
                ));
            } else {
                self.status("A gyors chat overlay bezárva.");
            }
        }
        if self.typing.is_none() && self.quick_after.is_none() {
            if let Some(ev) = self.deferred.pop_front() {
                self.handle_input(ev, desktop);
            }
        }
    }
    fn permission(&mut self, ev: &Value) {
        let id = ev["id"].as_u64().unwrap_or_default();
        let source = str_field(ev, "origin");
        let allowed = !self.quit
            && !self.loading
            && delivery::microphone(ev["audio"] == true, source, str_field(ev, "url"))
            && delivery::microphone(true, source, &self.url);
        if !allowed {
            self.qt.call("resolve", json!({"id":id,"value":false}));
            return;
        }
        self.permissions.insert(id, source.to_owned());
        if self.permissions.len() == 1 {
            self.log.event(
                "browser.permission_requested",
                "",
                json!({"kind":"microphone"}),
            );
            self.qt.call("ask",json!({"text":"Engedélyezed a ChatGPT számára a mikrofon használatát?",
                "detail":"A mikrofon a hangbeszélgetéshez szükséges. Csak a ChatGPT aktuális oldalának adsz hozzáférést."}));
        }
    }
    fn decide(&mut self, ev: &Value) {
        let page = str_field(ev, "url");
        for (id, source) in self.permissions.drain() {
            let grant = ev["accepted"] == true
                && !self.quit
                && !self.loading
                && delivery::microphone(true, &source, page)
                && delivery::microphone(true, &source, &self.url);
            self.qt
                .call("resolve", json!({"id":id,"value":grant,"url":page}));
            self.log.event(
                "browser.permission_decided",
                "",
                json!({"kind":"microphone","accepted":grant}),
            );
        }
    }

    fn page_changed(&mut self, ev: &Value) {
        self.url = str_field(ev, "url").to_owned();
        if delivery::origin(&self.url).is_none() {
            self.ready = false;
            self.injection = None;
            if self.current.as_ref().is_some_and(|d| d.launched) {
                self.stop_current();
                self.overlay("", false);
            }
            self.status("Külső oldal – automatizálás kikapcsolva");
        }
    }
    pub fn event(&mut self, ev: &Value) -> Result<()> {
        match str_field(ev, "event") {
            "close"
                if self.qt.info()["tray"] == true && (self.isolated || ui::tray_available()) =>
            {
                self.log
                    .event("window.close_requested", "", json!({"cancelled":true}));
                self.qt.flag("hide", true);
                if !self.tray_notice {
                    self.qt.call("notice",json!({"text":"Az alkalmazás a tálcán fut tovább. Dupla kattintással visszahozhatod."}));
                    self.tray_notice = true;
                }
            }
            "quit" | "close" => {
                self.log
                    .event("window.close_requested", "", json!({"cancelled":false}));
                self.quit = true;
            }
            "activate" => {
                self.log
                    .event("instance.activation_received", "", json!({}));
                self.show();
            }
            "theme" if !self.isolated => ui::theme(&self.qt.info()),
            "toggle" => {
                if self.hidden {
                    self.show();
                } else {
                    self.qt.flag("hide", true);
                }
            }
            "visibility" => {
                self.hidden = ev["hidden"] == true;
                if !self.hidden {
                    self.overlay("", false);
                }
                self.sync_view(true);
            }
            "recommended" => self.sync_view(true),
            "menu_button" => self.show_drawer(!self.drawer),
            "escape" | "close_drawer_button" => self.show_drawer(false),
            "save_settings_button" => self.save(false)?,
            "reset_defaults_button" => self.save(true)?,
            "logs" if !self.isolated => {
                if !ui::open(&self.store.root.join("logs").to_string_lossy()) {
                    self.error("A naplómappa nem nyitható meg.");
                }
            }
            "record" => {
                if let Some(key) = Binding::recorded(
                    ev["key"].as_u64().unwrap_or_default() as u32,
                    ev["qtKey"].as_i64().map(|k| k as u32),
                    ev["modifiers"].as_u64().unwrap_or_default() as u32,
                    !self.isolated,
                ) {
                    ui::binding(self.qt, str_field(ev, "field"), &key.label(false));
                }
            }
            "editor" => {
                self.editor = str_field(ev, "field").to_owned();
                if !self.editor.is_empty() {
                    self.cancel_arm();
                    self.quick_after = None;
                }
                if !self.isolated {
                    self.hooks.editor(self.editor.clone());
                }
            }
            "open_chatgpt_button" => {
                self.show_drawer(false);
                if self.busy() {
                    self.status(BUSY);
                } else {
                    self.settings = ui::read(self.qt, &self.settings);
                    if !self.loading {
                        self.navigate(None);
                    }
                    self.opening = true;
                }
            }
            "send_prompt_now_button" => self.manual(),
            "cancel_button" => self.qt.flag("quick", false),
            "submit_button" => self.quick(str_field(ev, "text"))?,
            "image" => {
                self.log.event(
                    "capture.image_encoded",
                    "",
                    json!({"image_bytes":ev["image_bytes"],"image_width":ev["image_width"],
                    "image_height":ev["image_height"],"image_encoding_ms":ev["image_encoding_ms"]}),
                );
                self.image(str_field(ev, "png").to_owned())?;
            }
            "cancel_arm" => self.cancel_arm(),
            "console" => {
                let level = match ev["level"].as_u64() {
                    Some(2) => "ERROR",
                    Some(1) => "WARNING",
                    _ => "DEBUG",
                };
                self.log.record(
                    level,
                    "browser.console",
                    "",
                    json!({"severity":ev["level"],"line_number":ev["line_number"],
                    "text_length":ev["text_length"],"source":"webengine"}),
                );
            }
            "qt_message" => {
                let level = match ev["code"].as_i64() {
                    Some(1) => "WARNING",
                    Some(2) => "ERROR",
                    Some(3) => "CRITICAL",
                    Some(4) => "INFO",
                    _ => "DEBUG",
                };
                self.log.record(
                    level,
                    "qt.message",
                    "",
                    json!({"source":"qt","code":ev["code"],"text_length":ev["text_length"]}),
                );
            }
            "oversize" => {
                self.cancel_arm();
                self.error("A kép túl nagy. Legfeljebb 40 millió képpont és 20 MiB PNG-adat engedélyezett.");
            }
            "permission" => self.permission(ev),
            "decision" => self.decide(ev),
            "start" => {
                self.permissions.clear();
                self.injection = None;
                self.log.event("browser.load_started", "", json!({}));
                self.ready = false;
                self.loading = true;
                self.load_started = Instant::now();
                if self.current.as_ref().is_some_and(|d| d.launched) {
                    self.stop_current();
                    self.overlay("", false);
                }
                self.status("A ChatGPT oldal betöltése folyamatban.");
            }
            "url" => self.page_changed(ev),
            "load" => {
                self.loading = false;
                self.page_changed(ev);
                self.log.event("browser.load_finished","",json!({"success":ev["ok"],"duration_ms":self.load_started.elapsed().as_millis()}));
                if ev["ok"] == true
                    && (self.opening || self.current.is_some())
                    && delivery::origin(&self.url).is_none()
                {
                    self.page_error("Az automatizálás csak a ChatGPT HTTPS oldalán használható.");
                } else if ev["ok"] == true {
                    self.inject();
                } else {
                    self.page_error("A böngészőoldal nem töltődött be rendesen.");
                }
            }
            "terminated" => {
                self.log.record(
                    "ERROR",
                    "browser.renderer_terminated",
                    "",
                    json!({"exit_code":ev["code"]}),
                );
                self.permissions.clear();
                self.loading = false;
                self.page_error(
                    "A ChatGPT böngészőfolyamata leállt. Nyisd meg újra a ChatGPT oldalt.",
                );
                self.invalidate(&config::id(), "renderer_crash")?;
                self.overlay("", false);
            }
            "js" => {
                self.script_response(ev["id"].as_u64().unwrap_or_default() as u32, &ev["data"])?
            }
            _ => {}
        }
        Ok(())
    }
    pub fn step(&mut self, wait: u32) {
        let batch = self.qt.step(wait);
        let mut keys = self.hooks.events();
        // Esc és Win+Shift+S a sorban már váró képet sem engedélyezheti.
        if keys.iter().any(|k| matches!(k, Event::Cancel)) {
            self.cancel_arm();
        }
        for ev in batch {
            if let Err(e) = self.event(&ev) {
                self.log
                    .record("ERROR", "window.operation_failed", "", json!({}));
                self.error(&e.to_string());
            }
            if self.quit {
                return;
            }
        }
        if !self.isolated {
            let mut desktop = input::WindowsDesktop(self.log);
            while let Some(k) = keys.pop_front() {
                self.handle_input(k, &mut desktop);
            }
        }
        let now = Instant::now();
        if self.capture.expired(now) {
            self.cancel_arm();
            self.log.event("capture.permission_expired", "", json!({}));
            self.status("A képkivágásra várás lejárt. Indíts új kivágást a saját gyorsgombbal.");
        }
        if self.loading
            && self.load_started.elapsed() > ms(self.settings.page_ready_timeout_ms as u64 + 5000)
        {
            self.loading = false;
            self.ready = false;
            self.page_error("A ChatGPT oldal nem töltődött be időben.");
        }
        if self.injection.is_some_and(|(_, until)| now >= until) {
            self.injection = None;
            self.page_error("Nem sikerült betölteni az oldalautomatizálást.");
        }
        self.ocr_events();
        if let Err(e) = self.next_image(now) {
            self.overlay("", false);
            self.error(&e.to_string());
        }
        self.advance_delivery(now);
        if !self.isolated {
            self.tick_input(now, &mut input::WindowsDesktop(self.log));
        }
        self.sync_view(false);
        if now.duration_since(self.diagnostics) >= ms(15000) {
            let pid = self.qt.info()["pid"].as_u64().unwrap_or_default() as u32;
            let mut fields = self.resources.snapshot(pid);
            fields["lag_ms"] = json!(now
                .duration_since(self.diagnostics)
                .as_millis()
                .saturating_sub(15000));
            fields["pending_count"] = json!(self.capture.count());
            fields["background"] = json!(self.hidden);
            self.log.event("runtime.snapshot", "", fields);
            self.diagnostics = now;
        }
        if !self.isolated && now.duration_since(self.awake) >= ms(50000) {
            ui::awake(self.settings.monitoring_enabled);
            self.awake = now;
        }
    }
    pub fn run(&mut self) -> Result<bool> {
        while !self.quit {
            let wait = if self.typing.is_some() {
                3
            } else if self.current.is_some() || self.ocr.is_some() || self.quick_after.is_some() {
                10
            } else {
                20
            };
            self.step(wait);
        }
        self.stop_current();
        self.cancel_arm();
        if !self.isolated && !self.restart {
            self.store
                .set("settings", json!(ui::read(self.qt, &self.settings)))?;
        }
        Ok(self.restart)
    }
}
impl Drop for App<'_> {
    fn drop(&mut self) {
        self.worker.shutdown();
        self.hooks = Hooks::default();
        if !self.isolated {
            ui::awake(false);
        }
        // A már elindított Windows-hívás végét megvárjuk. Ezalatt a Qt kezeli
        // a saját eseményeit, új felhasználói műveletet nem indítunk.
        if self.ocr.is_some() && !self.worker.finished() {
            self.status("Az OCR leállítása folyamatban.");
        }
        while !self.worker.finished() {
            self.qt.step(25);
        }
    }
}
