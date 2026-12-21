use crate::config::{id, Settings};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use url::Url;

pub const SCRIPT: &str = include_str!("../gpttranslator/automation.js");
pub const VERSION: &str = "2026-10-15-gpttranslator-1";

pub fn origin(url: &str) -> Option<&'static str> {
    let u = Url::parse(url).ok()?;
    let authority = url.split_once("://")?.1.split(['/', '?', '#']).next()?;
    if u.scheme() != "https"
        || u.port_or_known_default() != Some(443)
        || !u.username().is_empty()
        || u.password().is_some()
        || authority.contains(['@', '\\', '%'])
    {
        return None;
    }
    match u.host_str()? {
        "chatgpt.com" => Some("chatgpt.com"),
        "chat.openai.com" => Some("chat.openai.com"),
        _ => None,
    }
}
pub fn microphone(audio: bool, source: &str, page: &str) -> bool {
    audio && origin(source).is_some() && origin(source) == origin(page)
}
/// A lap a Qt-hívás és a JavaScript végrehajtása között is válthat címet.
/// A betöltött dokumentumban ismét ellenőrizzük a tényleges eredetet.
pub fn guarded(url: &str, script: &str) -> Option<String> {
    let host = origin(url)?;
    Some(format!(
        r#"if (window.top === window && location.protocol === "https:" &&
            location.hostname === "{host}" && (!location.port || location.port === "443") &&
            !location.username && !location.password) {{
            {script}
        }} else {{ null; }}"#
    ))
}
pub fn install() -> String {
    let ready=format!("typeof window.__gptTranslatorDeliver==='function' && window.__gptTranslatorDeliverVersion==='{VERSION}'");
    format!("(()=>{{ if(!({ready})){{\n{SCRIPT}\n}} return {ready}; }})()")
}

pub fn quick(text: &str) -> String {
    format!("Quick chat text to translate:\n\n{}", text.trim())
}
pub fn candidates(readings: &[String]) -> String {
    let list = readings
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}.\n{}", i + 1, s))
        .collect::<Vec<_>>()
        .join("\n\n");
    format!("OCR candidates from the same image:\n\n{list}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Prompt,
    Quick,
    Image,
    Ocr,
}
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Prompt => "prompt",
            Self::Quick => "quick_chat",
            Self::Image => "image",
            Self::Ocr => "ocr",
        }
    }
}
#[derive(Debug)]
pub struct Job {
    pub id: String,
    pub kind: Kind,
    pub text: String,
    pub png: String,
    pub copy: bool,
    pub timeout: u32,
}
impl Job {
    pub fn new(kind: Kind, text: String, png: String, s: &Settings) -> Self {
        Self {
            id: id(),
            kind,
            text,
            png,
            copy: kind == Kind::Quick || kind != Kind::Prompt && s.copy_response_to_clipboard,
            timeout: s.page_ready_timeout_ms,
        }
    }
    pub(crate) fn payload(&self) -> Value {
        let image = self.kind == Kind::Image;
        let mut data = json!({
            "prompt":self.text,"imageDataUrl":if image {format!("data:image/png;base64,{}",self.png)}else{String::new()},
            "imageMimeType":if image{"image/png"}else{""},"imageFilename":if image{"snip.png"}else{""},
            "autoSubmit":true,"copyResponseToClipboard":self.copy,"pageReadyTimeoutMs":self.timeout,
            "responseTimeoutMs":180000,"deliveryCallId":self.id,"progressCallId":format!("{}-progress",self.id),
            "diagnosticCallId":format!("{}-diagnostics",self.id)
        });
        if self.kind != Kind::Prompt {
            data["waitForResponse"] = json!(true);
        }
        data
    }
    pub fn launch(&self) -> String {
        Self::script(&self.payload())
    }
    pub(crate) fn script(payload: &Value) -> String {
        let payload = payload.to_string().replace("</", "<\\/");
        // Egy hívás kizárólag egyszer indulhat. Egy elveszett callback után is
        // ugyanannak a Promise-nak az eredményét kérdezzük le.
        format!(
            r#"(()=>{{
          const data={payload}, id=data.deliveryCallId;
          const results=window.__gptTranslatorResults??=Object.create(null);
          window.__gptTranslatorProgress??=Object.create(null);
          const save=r=>{{if(!r?.cancelled&&!window.__gptTranslatorIsDeliveryCancelled?.(id))results[id]=JSON.stringify(r);}};
          window.__gptTranslatorDeliver(data).then(save).catch(e=>save({{ok:false,error:String(e)}}));
          return true;
        }})()"#
        )
    }
    pub fn budget_ms(&self) -> u64 {
        let p = u64::from(self.timeout).clamp(20, 120000);
        let mut ms = p + 180000 + 70000;
        if self.kind == Kind::Image {
            ms += 3 * (3 * p.min(60000) + p + p.min(1800) + 15000 + 5 * 2200 + p.min(8000))
                + 2 * p.min(2500);
        }
        ms
    }
}
pub struct Delivery {
    pub job: Job,
    pub launched: bool,
    pub until: Instant,
    pub next: Instant,
    pub polling: Option<(u32, Instant)>,
    pub progress_seq: u64,
    pub diagnostic_seq: u64,
    pub follow: Option<Follow>,
    pub notified: bool,
    pub started: Instant,
}
pub struct Follow {
    pub key: String,
    pub start: Instant,
    pub activity: Instant,
    pub errors: u8,
    pub draining: bool,
}
impl Delivery {
    pub fn new(job: Job) -> Self {
        let now = Instant::now();
        Self {
            until: now + Duration::from_millis(job.timeout as u64 + 15000),
            job,
            launched: false,
            next: now,
            polling: None,
            progress_seq: 0,
            diagnostic_seq: 0,
            follow: None,
            notified: false,
            started: now,
        }
    }
    pub fn query(&self) -> String {
        let id = &self.job.id;
        let progress = self
            .follow
            .as_ref()
            .map(|v| v.key.clone())
            .unwrap_or_else(|| format!("{id}-progress"));
        format!(
            r#"JSON.stringify({{
            result:window.__gptTranslatorResults?.["{id}"]??null,
            progress:window.__gptTranslatorProgress?.[{}]??null,
            diagnostics:window.__gptTranslatorDiagnostics?.["{id}-diagnostics"]??[]
        }})"#,
            json!(progress)
        )
    }
    pub fn cleanup(&self, cancel: bool, preserve: bool) -> String {
        let id = &self.job.id;
        let end = if let Some(f) = &self.follow {
            format!("const key={}; window.__gptTranslatorStopResponseFollowUp?.(key,{{emitDone:false}});delete window.__gptTranslatorProgress?.[key];",json!(f.key))
        } else {
            String::new()
        };
        format!(
            r#"(()=>{{
            {end}
            if({cancel})window.__gptTranslatorCancelDelivery?.("{id}");
            delete window.__gptTranslatorResults?.["{id}"];
            delete window.__gptTranslatorProgress?.["{id}-progress"];
            if(!{preserve})delete window.__gptTranslatorDiagnostics?.["{id}-diagnostics"];
        }})()"#
        )
    }
    pub fn follow_up(&mut self, key: &str, now: Instant) {
        self.follow = Some(Follow {
            key: key.to_owned(),
            start: now,
            activity: now,
            errors: 0,
            draining: false,
        });
        self.progress_seq = 0;
        self.next = now + Duration::from_millis(180);
        self.polling = None;
    }
    pub fn expired(&self, now: Instant) -> bool {
        if let Some(f) = &self.follow {
            f.errors >= 5
                || now.duration_since(f.start) >= Duration::from_secs(120)
                || self.notified && now.duration_since(f.activity) >= Duration::from_secs(20)
        } else {
            now >= self.until
        }
    }
    // A határidő pillanatában már ott lehet a kész válasz a Chromium saját
    // tárolójában. Pontosan egy utolsó lekérdezést még befejezünk.
    pub fn close_due(&mut self, now: Instant) -> bool {
        if !self.expired(now) {
            return false;
        }
        let Some(f) = &mut self.follow else {
            return true;
        };
        if f.errors >= 5 {
            return true;
        }
        if let Some((_, end)) = self.polling {
            return f.draining && now >= end;
        }
        if f.draining {
            return true;
        }
        f.draining = true;
        self.next = now;
        false
    }
    pub fn progress<'a>(&mut self, v: &'a Value, now: Instant) -> Option<&'a str> {
        let seq = v["seq"].as_u64()?;
        if seq <= self.progress_seq {
            return None;
        }
        self.progress_seq = seq;
        if let Some(f) = self.follow.as_mut() {
            f.activity = now;
            f.errors = 0;
        }
        if v["kind"] != "assistant_response" || v["complete"] != true {
            return None;
        }
        v["text"].as_str().map(str::trim).filter(|x| !x.is_empty())
    }
}
pub fn result_text(v: &Value) -> Option<&str> {
    if v["ok"] == false || v["assistantResponseComplete"] == false {
        return None;
    }
    v["assistantResponseText"]
        .as_str()
        .map(str::trim)
        .filter(|x| !x.is_empty())
}

#[derive(Default)]
pub struct Capture {
    arm: Option<(Instant, String)>,
    queue: VecDeque<(Instant, String, String)>,
}
impl Capture {
    pub fn arm(&mut self, now: Instant) -> String {
        let key = id();
        self.arm = Some((now + Duration::from_secs(45), key.clone()));
        key
    }
    pub fn cancel(&mut self) {
        self.arm = None;
    }
    pub fn expired(&self, now: Instant) -> bool {
        self.arm.as_ref().is_some_and(|(until, _)| now >= *until)
    }
    pub fn count(&self) -> usize {
        self.queue.len()
    }
    pub fn accept(
        &mut self,
        now: Instant,
        png: String,
        active: bool,
    ) -> Result<Option<String>, &'static str> {
        let Some((until, key)) = self.arm.take() else {
            return Ok(None);
        };
        if !active || now >= until || png.is_empty() {
            return Ok(None);
        }
        if self.queue.len() >= 4 {
            return Err("A képek várakozási sora megtelt. Várd meg a feldolgozást, majd készíts új kivágást.");
        }
        self.queue
            .push_back((now + Duration::from_millis(120), key.clone(), png));
        Ok(Some(key))
    }
    pub fn take(&mut self, now: Instant) -> Option<(String, String)> {
        if self.queue.front()?.0 > now {
            return None;
        }
        let (_, key, png) = self.queue.pop_front()?;
        Some((key, png))
    }
}

#[derive(Default)]
pub struct Translation {
    pub latest: String,
    pub text: String,
    pub revision: u64,
}
impl Translation {
    pub fn invalidate(&mut self, key: &str) {
        self.latest = key.to_owned();
        self.text.clear();
        self.revision += 1;
    }
    pub fn finish(&mut self, key: &str, text: &str) -> bool {
        if self.latest != key || text.trim().is_empty() || self.text == text {
            return false;
        }
        self.text = text.to_owned();
        self.revision += 1;
        true
    }
}
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct Lifecycle {
    pub host: bool,
    pub visible: bool,
    pub interval: u32,
}
pub fn lifecycle(hidden: bool, active: bool, s: &Settings) -> Lifecycle {
    Lifecycle {
        host: hidden && (s.keep_chatgpt_in_background || active),
        visible: !hidden || active,
        interval: if !hidden || !active {
            0
        } else if s.game_mode_enabled {
            40
        } else {
            20
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trusted() {
        for u in [
            "https://chatgpt.com",
            "https://chat.openai.com:443/c/42",
            "HTTPS://CHATGPT.COM/?x=@a",
        ] {
            assert!(origin(u).is_some());
        }
        for u in [
            "https://chatgpt.com.ev.il",
            "http://chatgpt.com",
            "https://bad@chatgpt.com",
            "https://@chatgpt.com",
            "https://chatgpt.com:444/",
            "file:///test",
            "https://chatgpt.com./",
            "https://chatgpt.com\\@evil",
            "blob:https://chatgpt.com/1",
        ] {
            assert!(origin(u).is_none(), "{u}");
        }
    }
    #[test]
    fn permission_requires_current_audio_origin() {
        let page = "https://chatgpt.com/chat";
        assert!(microphone(true, "https://chatgpt.com:443", page));
        assert!(!microphone(false, page, page));
        assert!(!microphone(true, "https://chat.openai.com", page));
        assert!(!microphone(
            true,
            "https://example.com",
            "https://example.com"
        ));
    }
    #[test]
    fn payload_matches_original() {
        let s = Settings {
            copy_response_to_clipboard: false,
            ..Settings::default()
        };
        let q = Job::new(Kind::Quick, quick("    <b>ő</b>  "), "".into(), &s);
        assert!(q.copy);
        assert_eq!(
            q.payload()["prompt"],
            "Quick chat text to translate:\n\n<b>ő</b>"
        );
        assert!(q.launch().contains("<\\/b>"));
        let i = Job::new(Kind::Image, String::new(), "AA==".into(), &s);
        assert!(!i.copy);
        assert_eq!(i.payload()["imageDataUrl"], "data:image/png;base64,AA==");
        assert_eq!(i.payload()["waitForResponse"], true);
        assert_eq!(
            candidates(&["egy".into(), "kettő".into()]),
            "OCR candidates from the same image:\n\n1.\negy\n\n2.\nkettő"
        );
        assert_eq!(q.budget_ms(), 275000);
        assert_eq!(i.budget_ms(), 687400);
        assert!(SCRIPT.contains(VERSION));
    }
    #[test]
    fn one_shot_and_bounded_queue() {
        let mut cap = Capture::default();
        let now = Instant::now();
        assert_eq!(cap.accept(now, "a".into(), true), Ok(None));
        cap.arm(now);
        cap.cancel();
        assert_eq!(cap.accept(now, "a".into(), true), Ok(None));
        cap.arm(now);
        assert_eq!(
            cap.accept(now + Duration::from_secs(46), "a".into(), true),
            Ok(None)
        );
        cap.arm(now);
        assert_eq!(cap.accept(now, "a".into(), false), Ok(None));
        let mut ids = vec![];
        for _ in 0..4 {
            let key = cap.arm(now);
            assert!(!ids.contains(&key));
            ids.push(key.clone());
            assert_eq!(cap.accept(now, "same".into(), true), Ok(Some(key)));
            assert_eq!(cap.accept(now, "different".into(), true), Ok(None));
        }
        cap.arm(now);
        assert!(cap.accept(now, "full".into(), true).is_err());
        assert_eq!(cap.count(), 4);
        assert!(cap.take(now).is_none());
        for key in ids {
            assert_eq!(
                cap.take(now + Duration::from_millis(120)),
                Some((key, "same".into()))
            );
        }
    }
    #[test]
    fn newest_and_complete_only() {
        let mut t = Translation::default();
        t.invalidate("a");
        assert!(t.finish("a", "hello"));
        let revision = t.revision;
        t.invalidate("b");
        assert!(!t.finish("a", "late"));
        assert!(t.text.is_empty());
        assert!(t.finish("b", "hello"));
        assert!(t.revision > revision);
        assert!(!t.finish("b", "hello"));
        assert_eq!(
            result_text(
                &json!({"assistantResponseComplete":false,"assistantResponseText":"unfinished"})
            ),
            None
        );
    }
    #[test]
    fn late_answer_limits() {
        let mut d = Delivery::new(Job::new(
            Kind::Image,
            "".into(),
            "".into(),
            &Settings::default(),
        ));
        let t = Instant::now();
        d.follow_up("id", t);
        assert!(!d.expired(t + Duration::from_secs(21)));
        assert!(d.expired(t + Duration::from_secs(120)));
        let v = json!({"kind":"assistant_response","seq":1,"complete":false,"text":"abc"});
        assert_eq!(d.progress(&v, t), None);
        let v = json!({"kind":"assistant_response","seq":2,"complete":true,"text":"abc"});
        assert_eq!(d.progress(&v, t), Some("abc"));
        assert_eq!(d.progress(&v, t), None);
        d.notified = true;
        assert!(d.expired(t + Duration::from_secs(20)));
        d.follow.as_mut().unwrap().errors = 5;
        assert!(d.expired(t));
    }
    #[test]
    fn background_rendering() {
        let mut s = Settings::default();
        assert_eq!(lifecycle(false, true, &s).interval, 0);
        assert!(!lifecycle(true, false, &s).visible);
        assert_eq!(lifecycle(true, true, &s).interval, 20);
        s.game_mode_enabled = true;
        s.keep_chatgpt_in_background = false;
        assert_eq!(lifecycle(true, true, &s).interval, 40);
        assert!(!lifecycle(true, false, &s).host);
    }
    #[test]
    fn final_poll_once_at_deadline() {
        let mut d = Delivery::new(Job::new(
            Kind::Quick,
            "".into(),
            "".into(),
            &Settings::default(),
        ));
        for idle in [false, true] {
            let t = Instant::now();
            d.follow_up("id", t);
            d.notified = idle;
            let end = t + Duration::from_secs(if idle { 20 } else { 120 });
            assert!(!d.close_due(end));
            d.polling = Some((1, end + Duration::from_secs(3)));
            assert!(!d.close_due(end + Duration::from_secs(1)));
            assert!(d.close_due(end + Duration::from_secs(3)));
            d.polling = None;
            assert!(d.close_due(end));
        }
    }
}
