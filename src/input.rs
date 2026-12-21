//! Az alacsony szintű Windows-hook csak a beállított gyorsgombokat kezeli.
//! A GUI műveleteit az eseményhurok dolgozza fel, a hookban nincs fájlművelet.
use crate::{config::Settings, log::Log, ui};
use anyhow::{bail, ensure, Result};
use serde::Deserialize;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ptr::null_mut;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{GetLastError, SetLastError, HWND},
    System::LibraryLoader::GetModuleHandleW,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const ALT: u8 = 1;
const CTRL: u8 = 2;
const SHIFT: u8 = 4;
const WIN: u8 = 8;
const ALTGR: u8 = 16;
const OEM: [u8; 13] = [
    0xba, 0xbb, 0xbc, 0xbd, 0xbe, 0xbf, 0xc0, 0xdb, 0xdc, 0xdd, 0xde, 0xdf, 0xe2,
];
static MARKER: LazyLock<usize> = LazyLock::new(|| uuid::Uuid::new_v4().as_u128() as usize);
#[derive(Deserialize)]
struct Keys {
    labels: HashMap<u8, String>,
    aliases: HashMap<String, u8>,
    qt: HashMap<u32, u8>,
    #[serde(rename = "qtModifiers")]
    qt_modifiers: HashSet<u32>,
}
static KEYS: LazyLock<Keys> =
    LazyLock::new(|| serde_json::from_str(include_str!("../assets/keys.json")).unwrap());

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Binding {
    pub mods: u8,
    pub vk: u8,
}
fn supported(k: u8) -> bool {
    k.is_ascii_uppercase() || k.is_ascii_digit() || OEM.contains(&k) || KEYS.labels.contains_key(&k)
}
fn base(k: u8) -> Option<char> {
    char::from_u32(unsafe { MapVirtualKeyExW(k as u32, 2, GetKeyboardLayout(0)) } & 0x7fff_ffff)
        .filter(|c| !c.is_control())
        .and_then(|c| c.to_uppercase().next())
}
fn keycode(c: char) -> Option<u8> {
    if c.is_ascii_alphanumeric() {
        return Some(c.to_ascii_uppercase() as u8);
    }
    if let Some(k) = OEM.iter().find(|k| base(**k) == Some(c)) {
        return Some(*k);
    }
    if c.len_utf16() > 1 {
        return None;
    }
    let mapped = unsafe { VkKeyScanExW(c as u16, GetKeyboardLayout(0)) };
    (mapped != -1).then_some(mapped as u8)
}
/// A Qt egyes eseményeknél nem ad Windows-billentyűkódot. A numerikus
/// billentyűzetet a fő számsortól ekkor is meg kell különböztetni.
fn qt_keycode(key: u32, modifiers: u32) -> Option<u8> {
    const KEYPAD: u32 = 0x2000_0000;
    const F1: u32 = 0x0100_0030;
    if modifiers & KEYPAD != 0 {
        match key {
            0x30..=0x39 => return Some(0x60 + (key - 0x30) as u8),
            0x2a => return Some(0x6a),
            0x2b => return Some(0x6b),
            0x2d => return Some(0x6d),
            0x2e | 0x2c => return Some(0x6e),
            0x2f => return Some(0x6f),
            _ => {}
        }
    }
    if let Some(&key) = KEYS.qt.get(&key) {
        return Some(key);
    }
    if (F1..F1 + 24).contains(&key) {
        return Some(0x70 + (key - F1) as u8);
    }
    char::from_u32(key)
        .filter(|c| !c.is_control())
        .and_then(keycode)
}
impl Binding {
    pub fn parse(raw: &str) -> Result<Self> {
        let mut token = raw.trim().to_uppercase();
        let mut mods = 0;
        while let Some((prefix, tail)) = token.split_once(['+', '-']) {
            let flag = match prefix.split_whitespace().collect::<String>().as_str() {
                "CTRL" | "CONTROL" => CTRL,
                "ALT" => ALT,
                "ALTGR" => ALTGR,
                "SHIFT" => SHIFT,
                "WIN" | "WINDOWS" | "META" => WIN,
                _ => break,
            };
            mods |= flag;
            token = tail.trim().to_owned();
        }
        if matches!(
            token.as_str(),
            "" | "CTRL" | "CONTROL" | "ALT" | "ALTGR" | "SHIFT" | "WIN" | "WINDOWS" | "META"
        ) {
            bail!("Adj meg egy fő billentyűt vagy egérgombot, például: Alt+C vagy Mouse 4");
        }
        if let Some(rest) = token.strip_prefix("NUM+") {
            token = format!("NUM {rest}");
        } else if let Some(rest) = token.strip_prefix("NUMPAD") {
            token = format!("NUM {}", rest.trim_start_matches([' ', '+']));
        } else if token.starts_with("NUM")
            && token.len() == 4
            && token.as_bytes()[3].is_ascii_digit()
        {
            token.insert(3, ' ');
        }
        if token == "FN" {
            bail!("Az Fn gombot a legtöbb eszköz nem továbbítja külön a Windowsnak.");
        }
        let key = if let Some(h) = token.strip_prefix("VK_").filter(|h| h.len() == 2) {
            u8::from_str_radix(h, 16).ok()
        } else if token.chars().count() == 1 {
            keycode(token.chars().next().unwrap())
        } else {
            KEYS.aliases.get(&token).copied().or_else(|| {
                KEYS.labels
                    .iter()
                    .find(|(_, s)| s.to_uppercase() == token)
                    .map(|(k, _)| *k)
            })
        };
        match key.filter(|k| supported(*k)) {
            Some(vk) => Ok(Self { mods, vk }),
            None => bail!("Nem támogatott gyorsbillentyű: {raw}"),
        }
    }
    pub fn recorded(key: u32, qt_key: Option<u32>, qt: u32, physical: bool) -> Option<Self> {
        let vk = if let Some(qt_key) = qt_key {
            if KEYS.qt_modifiers.contains(&qt_key) {
                return None;
            }
            let vk = if key == 0 {
                qt_keycode(qt_key, qt)?
            } else {
                u8::try_from(key).ok()?
            };
            if !supported(vk) || mouse(vk) {
                return None;
            }
            vk
        } else {
            u8::try_from(key).ok().filter(|k| mouse(*k))?
        };
        let mut mods = if physical { modifiers() } else { 0 };
        if qt & 0x4000_0000 != 0 {
            mods |= ALTGR;
        }
        if mods & ALTGR == 0 {
            if qt & 0x0400_0000 != 0 {
                mods |= CTRL;
            }
            if qt & 0x0800_0000 != 0 {
                mods |= ALT;
            }
        }
        if qt & 0x0200_0000 != 0 {
            mods |= SHIFT;
        }
        if qt & 0x1000_0000 != 0 {
            mods |= WIN;
        }
        Some(Self { mods, vk })
    }
    pub fn label(self, display: bool) -> String {
        let mut s = String::new();
        for (flag, name) in [
            (CTRL, "Ctrl"),
            (ALT, "Alt"),
            (ALTGR, "AltGr"),
            (SHIFT, "Shift"),
            (WIN, "Win"),
        ] {
            if self.mods & flag != 0 {
                s.push_str(name);
                s.push('+');
            }
        }
        let k = self.vk;
        if let Some(name) = KEYS.labels.get(&k) {
            s.push_str(name);
        } else if k.is_ascii_alphanumeric() {
            s.push(k as char);
        } else if let Some(c) = base(k).filter(|_| display) {
            s.push(c);
        } else {
            s.push_str(&format!("VK_{k:02X}"));
        }
        s
    }
}
pub fn display(raw: &str) -> String {
    Binding::parse(raw)
        .map(|b| b.label(true))
        .unwrap_or_else(|_| raw.to_owned())
}
fn detect_mods(down: impl Fn(i32) -> bool) -> u8 {
    let right = down(0xa5);
    let mut m = if right { ALTGR } else { 0 };
    if down(0xa3) || (!right && (down(0x11) || down(0xa2))) {
        m |= CTRL;
    }
    if down(0xa4) || (!right && down(0x12)) {
        m |= ALT;
    }
    if down(0x10) || down(0xa0) || down(0xa1) {
        m |= SHIFT;
    }
    if down(0x5b) || down(0x5c) {
        m |= WIN;
    }
    m
}
pub fn modifiers() -> u8 {
    detect_mods(|vk| unsafe { GetAsyncKeyState(vk) < 0 })
}
fn mouse(key: u8) -> bool {
    matches!(key, 5 | 6)
}
fn mask_menu(mods: u8) -> bool {
    mods & WIN != 0 || mods & ALT != 0 && mods & CTRL == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Clip,
    Type,
    Quick,
}
impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Self::Clip => "screen_clip",
            Self::Type => "type_out",
            Self::Quick => "quick_chat",
        }
    }
}
#[derive(Clone, Debug)]
pub enum Event {
    Cancel,
    Record(String, Binding),
    MaskFailed,
    Trigger {
        action: Action,
        generation: u64,
        target: usize,
        revision: u64,
    },
}

#[derive(Default)]
struct State {
    bindings: HashMap<Binding, Action>,
    held: HashSet<(u8, bool)>,
    editor: String,
    generation: u64,
    revision: u64,
    events: VecDeque<Event>,
    dirty: bool,
}
impl State {
    fn focus(&mut self, field: String) {
        if !field.is_empty() && self.editor != field {
            self.generation += 1;
        }
        self.editor = field;
        self.dirty = true;
    }
    fn configure(&mut self, s: &Settings) -> Vec<String> {
        self.generation += 1;
        self.bindings.clear();
        let mut errors = vec![];
        let mut removed = HashSet::new();
        for (act, enabled, v) in [
            (Action::Type, s.type_out_hotkey_enabled, &s.type_out_hotkey),
            (
                Action::Clip,
                s.screen_clip_hotkey_enabled,
                &s.screen_clip_hotkey,
            ),
            (
                Action::Quick,
                s.quick_chat_hotkey_enabled,
                &s.quick_chat_hotkey,
            ),
        ] {
            if !enabled {
                continue;
            }
            match Binding::parse(v) {
                Ok(k) => {
                    if removed.contains(&k) {
                        continue;
                    }
                    if self.bindings.insert(k, act).is_some() {
                        self.bindings.remove(&k);
                        removed.insert(k);
                        errors.push(format!("Ütközés: {} többször szerepel.", k.label(true)));
                    }
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
        self.dirty = true;
        errors
    }
    fn needed(&self) -> (bool, bool) {
        (
            !self.bindings.is_empty() || self.held.iter().any(|(k, _)| !mouse(*k)),
            !self.editor.is_empty()
                || self.bindings.keys().any(|b| mouse(b.vk))
                || self.held.iter().any(|(k, _)| mouse(*k)),
        )
    }
    fn event(&mut self, key: Binding, down: bool, injected: bool, target: usize) -> (bool, bool) {
        let press = (key.vk, injected);
        if !down {
            let swallowed = self.held.remove(&press);
            self.dirty |= swallowed;
            return (swallowed, false);
        }
        if self.held.iter().any(|(k, _)| *k == key.vk) {
            self.held.insert(press);
            return (true, false);
        }
        if !self.editor.is_empty() {
            if mouse(key.vk) {
                self.held.insert(press);
                self.events
                    .push_back(Event::Record(self.editor.clone(), key));
                return (true, false);
            }
            return (false, false);
        }
        if let Some(&action) = self.bindings.get(&key) {
            self.held.insert(press);
            if self.events.len() < 16 {
                self.events.push_back(Event::Trigger {
                    action,
                    generation: self.generation,
                    target,
                    revision: self.revision,
                });
            }
            return (true, mask_menu(key.mods));
        }
        if key.vk == 0x1b || (key.vk == b'S' && key.mods == WIN | SHIFT) {
            self.events.push_back(Event::Cancel);
        }
        (false, false)
    }
}
thread_local! {static STATE:RefCell<State>=RefCell::new(State::default());}
fn hook_event(key: u32, down: bool, injected: bool, extra: usize) -> bool {
    if key > 255 || (injected && extra == *MARKER) {
        return false;
    }
    let key = Binding {
        vk: key as u8,
        mods: modifiers(),
    };
    let target = unsafe { GetForegroundWindow() } as usize;
    let (eat, mask) = STATE.with_borrow_mut(|s| s.event(key, down, injected, target));
    // A SendInput visszahívhatja a hookot, ezért ekkorra a kölcsönzés már megszűnt.
    if mask && !send(&pair(key_input(0xff, 0, 0))) {
        STATE.with_borrow_mut(|s| s.events.push_back(Event::MaskFailed));
    }
    eat
}
unsafe extern "system" fn keyboard_hook(code: i32, msg: usize, data: isize) -> isize {
    if code == 0
        && matches!(
            msg as u32,
            WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP
        )
    {
        let k = &*(data as *const KBDLLHOOKSTRUCT);
        if hook_event(
            k.vkCode,
            matches!(msg as u32, WM_KEYDOWN | WM_SYSKEYDOWN),
            k.flags & LLKHF_INJECTED != 0,
            k.dwExtraInfo,
        ) {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, msg, data)
}
unsafe extern "system" fn mouse_hook(code: i32, msg: usize, data: isize) -> isize {
    if code == 0 && matches!(msg as u32, WM_XBUTTONDOWN | WM_XBUTTONUP) {
        let m = &*(data as *const MSLLHOOKSTRUCT);
        let x = m.mouseData >> 16;
        if (1..=2).contains(&x)
            && hook_event(
                x + 4,
                msg as u32 == WM_XBUTTONDOWN,
                m.flags & 1 != 0,
                m.dwExtraInfo,
            )
        {
            return 1;
        }
    }
    CallNextHookEx(null_mut(), code, msg, data)
}
#[derive(Default)]
pub struct Hooks {
    keyboard: HHOOK,
    mouse: HHOOK,
    pub last_error: u32,
}
impl Hooks {
    pub fn configure(&mut self, s: &Settings) -> Vec<String> {
        let mut errors = STATE.with_borrow_mut(|state| state.configure(s));
        if !self.sync() {
            errors.push("A Windows gyorsgombfigyelője nem indítható el.".into());
        }
        errors
    }
    pub fn editor(&mut self, field: String) {
        STATE.with_borrow_mut(|s| s.focus(field));
        self.sync();
    }
    pub fn revision(&self, r: u64) {
        STATE.with_borrow_mut(|s| s.revision = r);
    }
    pub fn generation(&self) -> u64 {
        STATE.with_borrow(|s| s.generation)
    }
    fn sync(&mut self) -> bool {
        STATE.with_borrow_mut(|s| s.dirty = false);
        self.last_error = 0;
        let mut ok = true;
        unsafe {
            for (handle, id, callback) in [
                (
                    &mut self.keyboard,
                    WH_KEYBOARD_LL,
                    Some(keyboard_hook as unsafe extern "system" fn(i32, usize, isize) -> isize),
                ),
                (&mut self.mouse, WH_MOUSE_LL, Some(mouse_hook)),
            ] {
                let (keyboard, side) = STATE.with_borrow(State::needed);
                let need = if id == WH_KEYBOARD_LL { keyboard } else { side };
                if need && handle.is_null() {
                    LazyLock::force(&MARKER);
                    *handle =
                        SetWindowsHookExW(id, callback, GetModuleHandleW(std::ptr::null()), 0);
                    if handle.is_null() {
                        self.last_error = GetLastError();
                        ok = false;
                        STATE.with_borrow_mut(|s| {
                            s.bindings
                                .retain(|b, _| id != WH_KEYBOARD_LL && !mouse(b.vk))
                        });
                    }
                } else if !need && !handle.is_null() && UnhookWindowsHookEx(*handle) != 0 {
                    *handle = null_mut();
                }
            }
            if !self.keyboard.is_null()
                && !STATE.with_borrow(State::needed).0
                && UnhookWindowsHookEx(self.keyboard) != 0
            {
                self.keyboard = null_mut();
            }
        }
        ok
    }
    pub fn events(&mut self) -> VecDeque<Event> {
        if STATE.with_borrow(|s| s.dirty) {
            self.sync();
        }
        STATE.with_borrow_mut(|s| std::mem::take(&mut s.events))
    }
    pub fn active(&self) -> bool {
        !self.keyboard.is_null() || !self.mouse.is_null()
    }
}
impl Drop for Hooks {
    fn drop(&mut self) {
        unsafe {
            for h in [self.keyboard, self.mouse] {
                if !h.is_null() {
                    UnhookWindowsHookEx(h);
                }
            }
        }
        STATE.with_borrow_mut(|s| *s = State::default());
    }
}

fn key_input(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: *MARKER,
            },
        },
    }
}
fn release(mut key: INPUT) -> INPUT {
    unsafe {
        key.Anonymous.ki.dwFlags |= KEYEVENTF_KEYUP;
    }
    key
}
fn pair(key: INPUT) -> [INPUT; 2] {
    [key, release(key)]
}
fn scan(vk: u16, layout: HKL) -> INPUT {
    let code = unsafe { MapVirtualKeyExW(vk.into(), MAPVK_VK_TO_VSC, layout) } as u16;
    if code == 0 {
        return key_input(vk, 0, 0);
    }
    let extra = if matches!(
        vk,
        0x21..=0x28 | 0x2d | 0x2e | 0x6f | 0x90 | 0x91 | 0x12 | 0x5c
    ) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    };
    key_input(0, code, KEYEVENTF_SCANCODE | extra)
}
fn character(c: char, layout: HKL, caps: bool) -> Vec<INPUT> {
    match c {
        '\r' => return vec![],
        '\n' => return pair(key_input(VK_RETURN, 0, 0)).to_vec(),
        '\t' => return pair(key_input(VK_TAB, 0, 0)).to_vec(),
        _ => {}
    }
    let mapped = if layout.is_null() || c.len_utf16() != 1 || (caps && c.is_alphabetic()) {
        -1
    } else {
        unsafe { VkKeyScanExW(c as u16, layout) }
    };
    if mapped == -1 || mapped & !0x7ff != 0 {
        return c
            .encode_utf16(&mut [0; 2])
            .iter()
            .flat_map(|ch| pair(key_input(0, *ch, KEYEVENTF_UNICODE)))
            .collect();
    }
    let mut keys = vec![];
    for (flag, k) in [(0x100, VK_SHIFT), (0x200, VK_CONTROL), (0x400, VK_MENU)] {
        if mapped & flag != 0 {
            keys.push(scan(k, layout));
        }
    }
    keys.push(scan((mapped & 255) as u16, layout));
    for i in (0..keys.len()).rev() {
        keys.push(release(keys[i]));
    }
    keys
}
fn partial_releases(sent: &[INPUT]) -> Vec<INPUT> {
    let mut pending: Vec<INPUT> = vec![];
    for &k in sent {
        // A saját bemeneti tömbben minden elem KEYBDINPUT.
        let key = unsafe { k.Anonymous.ki };
        if key.dwFlags & KEYEVENTF_KEYUP == 0 {
            pending.push(k);
        } else if let Some(i) = pending.iter().rposition(|v| {
            let other = unsafe { v.Anonymous.ki };
            (key.wVk, key.wScan, key.dwFlags)
                == (other.wVk, other.wScan, other.dwFlags | KEYEVENTF_KEYUP)
        }) {
            pending.remove(i);
        }
    }
    pending.into_iter().rev().map(release).collect()
}
fn send_with(inputs: &[INPUT], mut insert: impl FnMut(&[INPUT]) -> usize) -> bool {
    if inputs.is_empty() {
        return true;
    }
    let inserted = insert(inputs).min(inputs.len());
    if inserted == inputs.len() {
        return true;
    }
    let releases = partial_releases(&inputs[..inserted]);
    let mut left = &releases[..];
    for _ in 0..2 {
        if left.is_empty() {
            break;
        }
        left = &left[insert(left).min(left.len())..];
    }
    false
}
fn send(inputs: &[INPUT]) -> bool {
    send_with(inputs, |batch| unsafe {
        SendInput(
            batch.len() as u32,
            batch.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        ) as usize
    })
}

// A teszt ugyanazt a gyorsgomb- és begépelési állapotgépet járja végig
// a vágólap, az aktív ablak és a rendszer bemeneti sora nélkül.
pub trait Desktop {
    fn open_snip(&mut self) -> bool;
    fn activate(&mut self, handle: usize);
    fn focus(&self) -> usize;
    fn modifiers(&self) -> u8;
    fn write(
        &mut self,
        target: usize,
        c: char,
        request: &str,
        last_caps: &mut Option<bool>,
    ) -> bool;
}
pub struct WindowsDesktop<'a>(pub &'a Log);
impl Desktop for WindowsDesktop<'_> {
    fn open_snip(&mut self) -> bool {
        ui::open("ms-screenclip:")
    }
    fn activate(&mut self, handle: usize) {
        activate(handle);
    }
    fn focus(&self) -> usize {
        unsafe { GetForegroundWindow() as usize }
    }
    fn modifiers(&self) -> u8 {
        modifiers()
    }
    fn write(
        &mut self,
        target: usize,
        c: char,
        request: &str,
        last_caps: &mut Option<bool>,
    ) -> bool {
        let thread = unsafe { GetWindowThreadProcessId(target as HWND, null_mut()) };
        let layout = if thread == 0 {
            null_mut()
        } else {
            unsafe { GetKeyboardLayout(thread) }
        };
        let caps = unsafe { GetKeyState(VK_CAPITAL.into()) } & 1 != 0;
        if last_caps.replace(caps) != Some(caps) {
            self.0.record(
                "DEBUG",
                "typing.keyboard_state",
                request,
                serde_json::json!({"source":"caller_queue","kind":"caps_lock","enabled":caps}),
            );
        }
        let inputs = character(c, layout, caps);
        if self.focus() != target {
            return false;
        }
        let mut attempt = 0;
        send_with(&inputs, |batch| {
            let (n, code) = unsafe {
                SetLastError(0);
                let n = SendInput(
                    batch.len() as u32,
                    batch.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                ) as usize;
                (n, GetLastError())
            };
            if n != batch.len() {
                self.0.record("ERROR",if attempt==0{"typing.input_rejected"}else{"typing.release_rejected"},request,
                    serde_json::json!({"attempt":attempt,"count":n,"pending_count":batch.len().saturating_sub(n),"code":code}));
            }
            attempt += 1;
            n
        })
    }
}
pub struct Typing {
    target: usize,
    revision: u64,
    generation: u64,
    started: Instant,
    next: Instant,
    chars: std::vec::IntoIter<char>,
    sent: usize,
    last_caps: Option<bool>,
}
impl Typing {
    pub fn new(target: usize, revision: u64, generation: u64, text: &str) -> Result<Self> {
        ensure!(target != 0, "A begépeléshez nem azonosítható aktív ablak.");
        ensure!(!text.is_empty(),"Nincs kész fordítás a legutóbbi kéréshez. Várd meg a választ, vagy készíts új kivágást.");
        Ok(Self {
            target,
            revision,
            generation,
            started: Instant::now(),
            next: Instant::now(),
            chars: text.chars().collect::<Vec<_>>().into_iter(),
            sent: 0,
            last_caps: None,
        })
    }
    pub fn tick(
        &mut self,
        now: Instant,
        revision: u64,
        generation: u64,
        request: &str,
        desktop: &mut impl Desktop,
    ) -> Result<bool> {
        let target = self.target;
        let mut caps = self.last_caps;
        let outcome = self.advance(
            now,
            revision,
            generation,
            desktop.focus(),
            desktop.modifiers(),
            |c| desktop.write(target, c, request, &mut caps),
        );
        self.last_caps = caps;
        outcome
    }
    fn advance(
        &mut self,
        now: Instant,
        revision: u64,
        generation: u64,
        focus: usize,
        mods: u8,
        mut insert: impl FnMut(char) -> bool,
    ) -> Result<bool> {
        ensure!(
            revision == self.revision,
            "A begépelés megszakadt, mert a fordítás megváltozott."
        );
        ensure!(
            generation == self.generation,
            "A begépelés megszakadt, mert megváltozott a gyorsbillentyű beállítása."
        );
        ensure!(
            focus == self.target,
            "A begépelés megszakadt, mert megváltozott az aktív ablak."
        );
        if mods != 0 {
            ensure!(self.sent==0 && now.duration_since(self.started)<Duration::from_millis(1200),
                "A begépelés megszakadt. Engedd fel az Alt/Ctrl/Shift/Win gombokat, majd próbáld újra.");
            return Ok(false);
        }
        if now < self.next {
            return Ok(false);
        }
        let Some(c) = self.chars.next() else {
            return Ok(true);
        };
        ensure!(
            insert(c),
            "A Windows nem engedélyezte a szöveg teljes begépelését."
        );
        self.sent += 1;
        self.next = now + Duration::from_millis(12);
        Ok(false)
    }
}
pub fn activate(handle: usize) {
    if handle == 0 {
        return;
    }
    // A gyors chat a saját ablakunk. A két eseménysor csak az aktiválás idejére közös.
    unsafe {
        use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        let window = handle as HWND;
        let foreground = GetForegroundWindow();
        let owner = if foreground.is_null() {
            0
        } else {
            GetWindowThreadProcessId(foreground, null_mut())
        };
        let current = GetCurrentThreadId();
        let attached = owner != 0 && owner != current && AttachThreadInput(owner, current, 1) != 0;
        SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        BringWindowToTop(window);
        SetForegroundWindow(window);
        if attached {
            AttachThreadInput(owner, current, 0);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn b(s: &str) -> Binding {
        Binding::parse(s).unwrap()
    }
    #[test]
    fn roundtrip_all_keys() {
        for vk in (1..=255).filter(|k| supported(*k)) {
            for mods in 0..32 {
                let key = Binding { vk, mods };
                assert_eq!(b(&key.label(false)), key);
            }
        }
        for (alias, k) in &KEYS.aliases {
            assert_eq!(b(alias).vk, *k);
        }
    }
    #[test]
    fn qt_mapping_without_virtual_key() {
        let record = |native, qt, mods| Binding::recorded(native, Some(qt), mods, false);
        for (&key, &vk) in &KEYS.qt {
            assert_eq!(record(0, key, 0), Some(Binding { mods: 0, vk }));
        }
        for i in 0..24 {
            assert_eq!(
                record(0, 0x01000030 + i, 0),
                Some(b(&format!("F{}", i + 1)))
            );
        }
        const KEYPAD: u32 = 0x20000000;
        for digit in 0..10 {
            assert_eq!(
                record(0, 0x30 + digit, KEYPAD),
                Some(b(&format!("Num {digit}")))
            );
            assert_eq!(record(0, 0x30 + digit, 0), Some(b(&digit.to_string())));
        }
        for (c, label) in [
            ('*', "Num *"),
            ('+', "Num +"),
            ('-', "Num -"),
            ('.', "Num Decimal"),
            (',', "Num Decimal"),
            ('/', "Num /"),
        ] {
            assert_eq!(record(0, c as u32, KEYPAD), Some(b(label)));
        }
        for &modifier in &KEYS.qt_modifiers {
            assert_eq!(record(0x41, modifier, 0), None);
        }
        for native in [0x05, 0x06, 0x10, 0x11, 0x12, 0xa5, 0xff, 0x100] {
            assert_eq!(record(native, 0x41, 0), None);
        }
        assert_eq!(record(0xBD, 0x2a, 0x4C000000), Some(b("AltGr+VK_BD")));
        assert_eq!(record(0xBD, 0x2a, 0x0C000000), Some(b("Ctrl+Alt+VK_BD")));
        assert_eq!(record(0, 0x01ffffff, 0), None);
        assert_eq!(
            Binding::recorded(5, None, 0x04000000, false),
            Some(b("Ctrl+Mouse 4"))
        );
        assert_eq!(Binding::recorded(0x41, None, 0, false), None);
    }
    #[test]
    fn legacy_forms() {
        for (input, canonical) in [
            ("ctrl-alt-Shift-V", "Ctrl+Alt+Shift+V"),
            ("Num+0", "Num 0"),
            ("Num++", "Num +"),
            ("NumPad2", "Num 2"),
            ("Alt Gr + VK_BD", "AltGr+VK_BD"),
            ("windows+XButton1", "Win+Mouse 4"),
            ("F24", "F24"),
        ] {
            assert_eq!(b(input).label(false), canonical);
        }
        for invalid in [
            "", "Ctrl", "AltGr+", "Fn", "VK_01", "F25", "Mouse 6", "VK_FF",
        ] {
            assert!(Binding::parse(invalid).is_err());
        }
    }
    #[test]
    fn modifier_combinations() {
        let detect = |keys: &[i32]| detect_mods(|vk| keys.contains(&vk));
        assert_eq!(detect(&[0xa5, 0xa2, 0x11, 0x12]), ALTGR);
        assert_eq!(detect(&[0xa4, 0xa2]), ALT | CTRL);
        assert_eq!(
            detect(&[0xa5, 0xa3, 0x10, 0x5c]),
            ALTGR | CTRL | SHIFT | WIN
        );
        for m in [ALT, WIN, ALT | SHIFT, WIN | CTRL] {
            assert!(mask_menu(m));
        }
        for m in [0, CTRL, SHIFT, CTRL | ALT, ALTGR] {
            assert!(!mask_menu(m));
        }
    }
    #[test]
    fn swallow_only_configured_pairs() {
        let mut s = State::default();
        s.configure(&Settings::default());
        assert_eq!(s.needed(), (true, false));
        assert_eq!(s.event(b("V"), true, false, 1), (false, false));
        assert_eq!(s.event(b("Alt+V"), true, false, 1), (true, true));
        assert!(s.event(b("V"), true, true, 1).0);
        assert_eq!(s.events.len(), 1);
        s.configure(&Settings::isolated(true));
        assert_eq!(s.needed(), (true, false));
        assert!(s.event(b("V"), false, false, 1).0);
        assert!(!s.event(b("V"), false, false, 1).0);
        assert!(s.event(b("V"), false, true, 1).0);
        assert_eq!(s.needed(), (false, false));
    }
    #[test]
    fn recording_and_mouse() {
        let mut s = State::default();
        let data = Settings {
            screen_clip_hotkey: "Ctrl+Mouse 4".into(),
            ..Settings::default()
        };
        s.configure(&data);
        assert_eq!(s.needed(), (true, true));
        s.editor = "quick_chat_hotkey".into();
        assert!(!s.event(b("Alt+V"), true, false, 0).0);
        assert!(s.event(b("Ctrl+Mouse 4"), true, true, 0).0);
        assert!(matches!(s.events.pop_front(), Some(Event::Record(..))));
        s.editor.clear();
        assert!(s.event(b("Mouse 4"), false, true, 0).0);
        assert!(!s.event(b("Mouse 5"), true, false, 0).0);
        assert!(s.event(b("Ctrl+Mouse 4"), true, true, 0).0);
        assert!(matches!(
            s.events.pop_front(),
            Some(Event::Trigger {
                action: Action::Clip,
                ..
            })
        ));
    }
    #[test]
    fn duplicate_bindings_dont_trigger() {
        let mut s = State::default();
        let d = Settings {
            screen_clip_hotkey: "ALT-V".into(),
            quick_chat_hotkey: "Alt+V".into(),
            ..Settings::default()
        };
        assert_eq!(s.configure(&d).len(), 1);
        assert!(s.bindings.is_empty());
    }
    #[test]
    fn escape_and_snip_cancel() {
        let mut s = State::default();
        s.configure(&Settings::default());
        for v in ["Esc", "Win+Shift+S"] {
            assert!(!s.event(b(v), true, false, 0).0);
            assert!(matches!(s.events.pop_front(), Some(Event::Cancel)));
        }
    }
    #[test]
    fn unicode_caps_and_control() {
        for c in "Árvíz Ő🧭".chars() {
            let keys = character(c, null_mut(), false);
            assert_eq!(keys.len(), 2 * c.len_utf16());
            for k in keys.as_chunks::<2>().0 {
                unsafe {
                    assert_eq!(k[0].Anonymous.ki.dwFlags, KEYEVENTF_UNICODE);
                    assert_eq!(
                        k[1].Anonymous.ki.dwFlags,
                        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
                    );
                }
            }
        }
        for (c, vk) in [('\n', VK_RETURN), ('\t', VK_TAB)] {
            assert_eq!(
                unsafe { character(c, null_mut(), false)[0].Anonymous.ki.wVk },
                vk
            );
        }
        assert!(character('\r', null_mut(), false).is_empty());
        assert_eq!(
            unsafe {
                character('A', GetKeyboardLayout(0), true)[0]
                    .Anonymous
                    .ki
                    .dwFlags
            },
            KEYEVENTF_UNICODE
        );
    }
    #[test]
    fn partial_send_releases_only_own_down_events() {
        let keys = [
            key_input(VK_SHIFT, 0, 0),
            key_input(65, 0, 0),
            release(key_input(65, 0, 0)),
            release(key_input(VK_SHIFT, 0, 0)),
        ];
        let mut calls = vec![];
        assert!(!send_with(&keys, |batch| {
            calls.push(
                batch
                    .iter()
                    .map(|k| unsafe { k.Anonymous.ki.wVk })
                    .collect::<Vec<_>>(),
            );
            if calls.len() == 1 {
                2
            } else {
                1
            }
        }));
        assert_eq!(calls, vec![vec![16, 65, 65, 16], vec![65, 16], vec![16]]);
        assert_eq!(partial_releases(&keys[..3]).len(), 1);
    }
    #[test]
    fn typing_snapshot() {
        for (rev, generation, focus) in [(0, 2, 3), (1, 0, 3), (1, 2, 0)] {
            let mut t = Typing::new(3, 1, 2, "szöveg").unwrap();
            assert!(t
                .advance(Instant::now(), rev, generation, focus, 0, |_| panic!())
                .is_err());
        }
        let mut t = Typing::new(3, 1, 2, "ab").unwrap();
        assert!(!t.advance(t.started, 1, 2, 3, ALT, |_| panic!()).unwrap());
        assert!(t
            .advance(
                t.started + Duration::from_secs(2),
                1,
                2,
                3,
                ALT,
                |_| panic!()
            )
            .is_err());
        let mut t = Typing::new(3, 1, 2, "ab").unwrap();
        assert!(!t.advance(Instant::now(), 1, 2, 3, 0, |c| c == 'a').unwrap());
        assert!(t.advance(Instant::now(), 1, 2, 4, 0, |_| panic!()).is_err());
        assert!(Typing::new(0, 1, 2, "a").is_err());
        assert!(Typing::new(3, 1, 2, "").is_err());
    }
}

#[cfg(test)]
mod native_tests {
    use super::*;
    use windows_sys::Win32::System::{StationsAndDesktops::*, Threading::GetCurrentThreadId};
    #[test]
    fn install_and_uninstall_on_private_desktop() {
        // A teszt saját, láthatatlan asztala nincs a beviteli asztalra kapcsolva.
        // Az eseményeket közvetlenül a callback kapja, SendInput hívás nélkül.
        std::thread::spawn(||unsafe{
            let original=GetThreadDesktop(GetCurrentThreadId());
            let name=crate::runtime::wide(&format!("GPTTranslator-{}",crate::config::id()));
            let desk=CreateDesktopW(name.as_ptr(),std::ptr::null(),std::ptr::null(),0,
                DESKTOP_CREATEWINDOW|DESKTOP_READOBJECTS|DESKTOP_WRITEOBJECTS|DESKTOP_HOOKCONTROL,std::ptr::null());
            assert!(!desk.is_null(),"{}",std::io::Error::last_os_error());
            assert_ne!(SetThreadDesktop(desk),0,"{}",std::io::Error::last_os_error());
            let mut hooks=Hooks::default();
            let mut settings=Settings{type_out_hotkey:"F19".into(),screen_clip_hotkey:"Mouse 4".into(),
                quick_chat_hotkey:"Mouse 5".into(),..Settings::default()};
            assert!(hooks.configure(&settings).is_empty());
            assert!(!hooks.keyboard.is_null()&&!hooks.mouse.is_null());
            let first=(hooks.keyboard,hooks.mouse);
            hooks.revision(17);
            assert!(hooks.configure(&settings).is_empty());
            assert_eq!(first,(hooks.keyboard,hooks.mouse));
            let key=KBDLLHOOKSTRUCT{vkCode:VK_F19 as u32,..Default::default()};
            let data=&key as *const _ as isize;
            assert_eq!(keyboard_hook(0,WM_KEYDOWN as usize,data),1);
            assert_eq!(keyboard_hook(0,WM_KEYDOWN as usize,data),1);
            assert_eq!(keyboard_hook(0,WM_KEYUP as usize,data),1);
            let mut keys=hooks.events();
            assert_eq!(keys.len(),1);
            assert!(matches!(keys.pop_front(),Some(Event::Trigger{action:Action::Type,revision:17,..})));
            for (x,expected) in [(1,Action::Clip),(2,Action::Quick)]{
                let m=MSLLHOOKSTRUCT{mouseData:x<<16,..Default::default()};
                let data=&m as *const _ as isize;
                assert_eq!(mouse_hook(0,WM_XBUTTONDOWN as usize,data),1);
                assert!(matches!(hooks.events().pop_front(),Some(Event::Trigger{action,..}) if action==expected));
                assert_eq!(mouse_hook(0,WM_XBUTTONUP as usize,data),1);
            }
            settings.quick_chat_hotkey_enabled=false;settings.screen_clip_hotkey_enabled=false;
            hooks.configure(&settings);
            assert!(hooks.mouse.is_null()&&!hooks.keyboard.is_null());
            hooks.editor("quick_chat_hotkey".into());
            assert!(!hooks.mouse.is_null());
            hooks.editor(String::new());
            assert!(hooks.mouse.is_null());
            hooks.configure(&Settings::isolated(true));
            assert!(!hooks.active());
            drop(hooks);
            assert_ne!(SetThreadDesktop(original),0);
            assert_ne!(CloseDesktop(desk),0);
        }).join().unwrap();
    }
    #[test]
    fn reconfiguring_and_recorder_cancel_activation() {
        let mut state = State::default();
        state.configure(&Settings::default());
        let key = Binding::parse("Alt+C").unwrap();
        state.event(key, true, false, 4711);
        let Some(Event::Trigger {
            generation, target, ..
        }) = state.events.pop_front()
        else {
            panic!()
        };
        assert_eq!(target, 4711);
        state.focus("quick_chat_hotkey".into());
        state.focus(String::new());
        assert_ne!(generation, state.generation);
        assert!(state.event(key, true, false, 999).0);
        assert!(state.events.is_empty());
        state.configure(&Settings::default());
        assert!(state.event(key, false, false, 999).0);
        assert!(!state.event(key, false, false, 999).0);
    }
    #[test]
    fn all_primary_keys_are_exclusive_until_their_source_releases() {
        for vk in (1..=255).filter(|k| supported(*k)) {
            for injected in [false, true] {
                for mods in [
                    0,
                    ALT,
                    WIN,
                    ALTGR,
                    ALT | CTRL,
                    SHIFT | WIN,
                    ALTGR | CTRL | SHIFT,
                ] {
                    let mut state = State::default();
                    let key = Binding { vk, mods };
                    let other = Binding {
                        vk,
                        mods: mods ^ CTRL,
                    };
                    state.bindings.insert(key, Action::Type);
                    state.bindings.insert(other, Action::Clip);
                    assert_eq!(state.event(key, true, injected, 7), (true, mask_menu(mods)));
                    assert_eq!(state.event(other, false, !injected, 7), (false, false));
                    assert_eq!(state.event(other, true, injected, 7), (true, false));
                    assert_eq!(state.event(other, true, !injected, 7), (true, false));
                    state.configure(&Settings::isolated(false));
                    assert_eq!(state.event(other, false, injected, 7), (true, false));
                    assert_eq!(state.event(key, false, !injected, 7), (true, false));
                    assert!(state.held.is_empty());
                    assert!(matches!(
                        state.events.pop_front(),
                        Some(Event::Trigger {
                            action: Action::Type,
                            ..
                        })
                    ));
                    assert!(state.events.is_empty());
                }
            }
        }
    }
    #[test]
    fn injected_own_events_are_ignored_and_menu_masks_are_exact() {
        assert!(!hook_event(0x1b, true, true, *MARKER));
        assert!(STATE.with_borrow(|s| s.events.is_empty()));
        for value in [ALT, ALT | SHIFT, WIN, WIN | CTRL] {
            assert!(mask_menu(value));
        }
        for value in [CTRL, CTRL | ALT, ALTGR, SHIFT, 0] {
            assert!(!mask_menu(value));
        }
        assert!(!supported(0xff));
        let mask = pair(key_input(0xff, 0, 0));
        for (i, key) in mask.iter().enumerate() {
            unsafe {
                assert_eq!(key.Anonymous.ki.wVk, 0xff);
                assert_eq!(key.Anonymous.ki.dwExtraInfo, *MARKER);
                assert_eq!(
                    key.Anonymous.ki.dwFlags,
                    if i == 0 { 0 } else { KEYEVENTF_KEYUP }
                );
            }
        }
    }
    #[test]
    fn held_recorded_side_buttons_are_independent() {
        let mut s = State::default();
        s.focus("type_out_hotkey".into());
        for vk in [5, 6] {
            for source in [false, true] {
                assert!(s.event(Binding { vk, mods: ALTGR }, true, source, 0).0);
            }
        }
        assert_eq!(s.events.len(), 2);
        s.focus(String::new());
        assert!(s.needed().1);
        for vk in [6, 5] {
            for source in [true, false] {
                assert!(s.event(Binding { vk, mods: 0 }, false, source, 0).0);
            }
        }
        assert_eq!(s.needed(), (false, false));
    }
    #[test]
    fn every_partial_write_releases_all_pending_inputs_once() {
        let layout = unsafe { GetKeyboardLayout(0) };
        for c in "ÁrvÍz Őű🔊aB+@?$\t\n".chars() {
            for caps in [true, false] {
                let inputs = character(c, layout, caps);
                assert!(partial_releases(&inputs).is_empty());
                for k in &inputs {
                    assert_eq!(unsafe { k.Anonymous.ki.dwExtraInfo }, *MARKER);
                }
                for inserted in 0..inputs.len() {
                    let mut actual = vec![];
                    let mut initial = true;
                    let result = send_with(&inputs, |slice| {
                        let n = if initial {
                            initial = false;
                            inserted
                        } else {
                            slice.len()
                        };
                        actual.extend_from_slice(&slice[..n]);
                        n
                    });
                    assert!(!result);
                    assert!(partial_releases(&actual).is_empty());
                }
            }
        }
    }
    #[test]
    fn changes_during_typing_prevent_sending_another_character() {
        for (revision, generation, focus, mods) in
            [(2, 1, 7, 0), (1, 3, 7, 0), (1, 1, 8, 0), (1, 1, 7, SHIFT)]
        {
            let mut typing = Typing::new(7, 1, 1, "hű").unwrap();
            let t = Instant::now();
            assert!(!typing.advance(t, 1, 1, 7, 0, |c| c == 'h').unwrap());
            assert!(typing
                .advance(
                    t + Duration::from_millis(12),
                    revision,
                    generation,
                    focus,
                    mods,
                    |_| panic!()
                )
                .is_err());
        }
    }
    #[test]
    fn loaded_layout_roundtrip_without_switching() {
        unsafe {
            let n = GetKeyboardLayoutList(0, null_mut());
            assert!(n > 0);
            let mut layouts = vec![null_mut(); n as usize];
            let count = GetKeyboardLayoutList(n, layouts.as_mut_ptr());
            assert!(count > 0);
            for &layout in &layouts[..count as usize] {
                for c in "ABCxyz0123".chars() {
                    let inputs = character(c, layout, false);
                    assert!(!inputs.is_empty());
                    assert!(partial_releases(&inputs).is_empty());
                }
                if (layout as usize) & 0xffff == 0x040e {
                    for c in "őúéáűíóüö".chars() {
                        let inputs = character(c, layout, false);
                        assert_eq!(
                            inputs[0].Anonymous.ki.dwFlags & KEYEVENTF_SCANCODE,
                            KEYEVENTF_SCANCODE
                        );
                    }
                }
            }
        }
    }
}
