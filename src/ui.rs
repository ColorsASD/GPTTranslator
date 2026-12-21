use crate::{
    config::{self, Settings},
    input::Binding,
    runtime::{wide, Qt},
};
use serde_json::{json, Value};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED},
    UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
};

// A Designer űrlap mezőnevei a korábbi vezérlők nevei. A fájlban továbbra is
// a 6.1-es JSON-kulcsokat használjuk, beleértve a webView és a ChatGpt írásmódot.
const FORM: [(&str, &str); 17] = [
    ("page_ready_timeout_ms", "pageReadyTimeoutMs"),
    ("monitoring_enabled", "monitoringEnabled"),
    ("prompt_template", "promptTemplate"),
    ("copy_response_to_clipboard", "copyResponseToClipboard"),
    ("ocr_text_from_clipboard_image", "ocrTextFromClipboardImage"),
    (
        "webview_gpu_acceleration_enabled",
        "webViewGpuAccelerationEnabled",
    ),
    ("nvidia_mouse_lag_fix_enabled", "nvidiaMouseLagFixEnabled"),
    ("screen_clip_hotkey_enabled", "screenClipHotkeyEnabled"),
    ("screen_clip_hotkey", "screenClipHotkey"),
    ("quick_chat_hotkey_enabled", "quickChatHotkeyEnabled"),
    ("quick_chat_hotkey", "quickChatHotkey"),
    ("type_out_hotkey_enabled", "typeOutHotkeyEnabled"),
    ("type_out_hotkey", "typeOutHotkey"),
    ("keep_chatgpt_in_background", "keepChatGptInBackground"),
    ("game_mode_enabled", "gameModeEnabled"),
    ("overlay_opacity_percent", "overlayOpacityPercent"),
    ("overlay_duration_seconds", "overlayDurationSeconds"),
];
pub fn binding(qt: &Qt, field: &str, raw: &str) {
    let (canonical, text) = Binding::parse(raw)
        .map(|key| (key.label(false), key.label(true)))
        .unwrap_or_else(|_| (raw.to_owned(), raw.to_owned()));
    qt.call(
        "binding",
        json!({"field":field,"raw":canonical,"text":text}),
    );
}
pub fn fill(qt: &Qt, s: &Settings) {
    let saved = json!(s);
    let mut args = json!({});
    for (field, key) in FORM {
        args[field] = saved[key].clone();
        if field.ends_with("_hotkey") {
            binding(qt, field, saved[key].as_str().unwrap_or_default());
        }
    }
    qt.call("fill", args);
}
pub fn read(qt: &Qt, previous: &Settings) -> Settings {
    let form = qt.call("form", json!({}));
    let mut saved = json!(previous);
    for (field, key) in FORM {
        saved[key] = form[field].clone();
    }
    let mut s = Settings::from_value(&saved);
    // F5 és F6 szándékosan is újrarögzíthető. A régi értékek cseréje csak betöltéskor fut.
    for (field, v) in [
        ("screen_clip_hotkey", &mut s.screen_clip_hotkey),
        ("type_out_hotkey", &mut s.type_out_hotkey),
    ] {
        if let Some(raw) = form[field].as_str().filter(|s| !s.is_empty()) {
            *v = raw.into();
        }
    }
    s.prompt_template = s.prompt_template.trim().into();
    if s.prompt_template.is_empty() {
        s.prompt_template = Settings::default().prompt_template;
    }
    s.chatgpt_url = config::HOME.into();
    s
}
pub fn open(target: &str) -> bool {
    unsafe {
        ShellExecuteW(
            null_mut(),
            wide("open").as_ptr(),
            wide(target).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}
pub fn awake(on: bool) {
    unsafe {
        SetThreadExecutionState(if on {
            ES_CONTINUOUS | ES_SYSTEM_REQUIRED
        } else {
            ES_CONTINUOUS
        });
    }
}
pub fn tray_available() -> bool {
    // A Qt Windows alatt üres, Intéző nélküli asztalon is jelezhet tálcát.
    // Ilyenkor az elrejtett ablakból a felhasználó már nem tudna kilépni.
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    unsafe { !FindWindowW(wide("Shell_TrayWnd").as_ptr(), null()).is_null() }
}
pub fn raise_overlay(info: &Value) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    };
    if let Some(hwnd) = info["hwnd"].as_u64().filter(|h| *h != 0) {
        unsafe {
            SetWindowPos(
                hwnd as _,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOSIZE | SWP_NOMOVE | SWP_NOACTIVATE,
            );
        }
    }
}
pub fn theme(info: &Value) {
    use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
    if let Some(hwnd) = info["hwnd"].as_u64().filter(|h| *h != 0) {
        for (attr, value) in [
            (20u32, 1u32),
            (33, 2),
            (34, 0x202020),
            (35, 0x202020),
            (36, 0xececec),
        ] {
            unsafe {
                DwmSetWindowAttribute(hwnd as _, attr, (&value as *const u32).cast(), 4);
            }
        }
    }
}
