//! Az elkülönített, élő próbaablak a qwindows.dll-t használja az elsődleges asztal érintése nélkül.
use anyhow::{ensure, Result};
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null;
use std::time::{Duration, Instant};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, RECT, WAIT_OBJECT_0},
    System::{StationsAndDesktops::*, Threading::*},
    UI::WindowsAndMessaging::*,
};

struct Desktop(HDESK);
impl Drop for Desktop {
    fn drop(&mut self) {
        unsafe {
            CloseDesktop(self.0);
        }
    }
}
struct Child(HANDLE);
impl Drop for Child {
    fn drop(&mut self) {
        unsafe {
            // Hiba esetén sem marad ablak nélküli példány. A fogantyú kizárólag a próba saját gyermekéé.
            if WaitForSingleObject(self.0, 1000) != WAIT_OBJECT_0 {
                TerminateProcess(self.0, 1);
                WaitForSingleObject(self.0, 5000);
            }
            CloseHandle(self.0);
        }
    }
}
#[derive(Default)]
struct Window {
    pid: u32,
    found: HWND,
    title: &'static str,
}
unsafe extern "system" fn find_window(hwnd: HWND, ptr: isize) -> i32 {
    let state = &mut *(ptr as *mut Window);
    let mut pid = 0;
    if GetWindowThreadProcessId(hwnd, &mut pid) == 0
        || (state.pid != 0 && pid != state.pid)
        || IsWindowVisible(hwnd) == 0
        || GetWindowLongW(hwnd, GWL_STYLE) as u32 & WS_CAPTION != WS_CAPTION
        || GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW != 0
    {
        return 1;
    }
    let mut text = [0u16; 96];
    let len = GetWindowTextW(hwnd, text.as_mut_ptr(), text.len() as i32);
    let title = String::from_utf16_lossy(&text[..len as usize]);
    if title == state.title || title.strip_suffix(" - GPTTranslator") == Some(state.title) {
        // A Qt már a végleges méret kiosztása előtt is jelezhet látható ablakot.
        let mut client = RECT::default();
        if IsIconic(hwnd) == 0
            && (GetClientRect(hwnd, &mut client) == 0 || client.right < 300 || client.bottom < 150)
        {
            return 1;
        }
        state.found = hwnd;
        return 0;
    }
    1
}
// Az első megjelenítéskor a Qt a WebEngine felület létrehozása miatt új
// HWND-t adhat. Ugyanazon folyamat látható főablakát keressük meg ismét.
unsafe fn current_window(
    desktop: HDESK,
    window: HWND,
    pid: u32,
    title: &'static str,
) -> Result<HWND> {
    let mut state = Window {
        pid,
        title,
        ..Default::default()
    };
    let until = Instant::now() + Duration::from_secs(5);
    while state.found.is_null() && Instant::now() < until {
        EnumDesktopWindows(
            desktop,
            Some(find_window),
            (&mut state as *mut Window) as isize,
        );
        if state.found.is_null() {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    ensure!(
        !state.found.is_null(),
        "A próbaablak eltűnt az eredeti folyamatból."
    );
    if window != state.found {
        println!("A Qt ugyanabban a folyamatban új ablakazonosítót adott.");
    }
    Ok(state.found)
}

unsafe fn close_window(
    desktop: HDESK,
    window: HWND,
    pid: u32,
    title: &'static str,
    child: HANDLE,
    root: &Path,
) -> Result<()> {
    // A bezárási kérést az aktuális főablak dolgozza fel, akkor is, ha
    // a WebEngine éppen a grafikus felület létrehozását fejezi be.
    let mut last = window;
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(150));
        let current = current_window(desktop, last, pid, title)?;
        if current == last {
            break;
        }
        last = current;
    }
    let mut value = 0;
    ensure!(
        SendMessageTimeoutW(
            last,
            WM_CLOSE,
            0,
            0,
            SMTO_BLOCK | SMTO_ABORTIFHUNG,
            5000,
            &mut value
        ) != 0,
        "A tesztablak nem vette át a bezárást. {}",
        std::io::Error::last_os_error()
    );
    if WaitForSingleObject(child, 15000) != WAIT_OBJECT_0 {
        let events = fs::read_to_string(root.join("logs/gpttranslator.jsonl")).unwrap_or_default();
        let recent = events
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|item| item["pid"] == pid)
            .rev()
            .take(12)
            .map(|item| format!("{} {:?}", item["event"], item["cancelled"].as_bool()))
            .collect::<Vec<_>>();
        anyhow::bail!("Az ablak nem zárult be. Azonosító érvényes = {}, látható = {}, legutóbbi események {recent:?}",IsWindow(last),IsWindowVisible(last));
    }
    Ok(())
}

// Hiba esetén előbb a saját tesztablakot zárjuk le. A csomagolt indító így
// még el tudja távolítani a gyermekfolyamat ideiglenes könyvtárát.
struct PackagedChild {
    process: Child,
    desktop: HDESK,
    window: HWND,
    pid: u32,
    title: &'static str,
}
impl Drop for PackagedChild {
    fn drop(&mut self) {
        unsafe {
            if WaitForSingleObject(self.process.0, 0) != WAIT_OBJECT_0 {
                if let Ok(window) = current_window(self.desktop, self.window, self.pid, self.title)
                {
                    PostMessageW(window, WM_CLOSE, 0, 0);
                    WaitForSingleObject(self.process.0, 5000);
                }
            }
        }
    }
}
fn exit_code(handle: HANDLE) -> u32 {
    let mut code = 0;
    unsafe {
        GetExitCodeProcess(handle, &mut code);
    }
    code
}

// A valódi ablak megjelenése önmagában még nem igazolja, hogy a Chromium
// betöltötte a lapot. Csak az ideiglenes profil saját eseményeit olvassuk.
fn wait_for_browser(root: &Path, pid: u32, gpu: bool) -> Result<()> {
    let path = root.join("logs/gpttranslator.jsonl");
    let until = Instant::now() + Duration::from_secs(40);
    loop {
        let mut loaded = false;
        let mut injected = false;
        let mut created = false;
        let data = fs::read_to_string(&path).unwrap_or_default();
        for line in data.lines() {
            let Ok(item) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if item["pid"] != pid {
                continue;
            }
            match item["event"].as_str() {
                Some("window.created") => {
                    ensure!(item["gpu_enabled"] == gpu && item["monitoring_enabled"] == false);
                    created = true;
                }
                Some("browser.load_finished") => loaded = item["success"] == true,
                Some("browser.automation_injected") if loaded => injected = true,
                Some(
                    "browser.renderer_terminated" | "translation.started" | "delivery.started",
                ) => anyhow::bail!("A böngésző leállt, vagy kéretlen küldés indult."),
                _ => {}
            }
        }
        if created && loaded && injected {
            println!(
                "A kezdőoldal betöltődött és az automatizálás elindult. GPU-gyorsítás = {gpu}."
            );
            return Ok(());
        }
        ensure!(
            Instant::now() < until,
            "A kezdőoldal betöltése nem igazolható. GPU-gyorsítás = {gpu}."
        );
        std::thread::sleep(Duration::from_millis(150));
    }
}
#[test]
#[ignore = "Valódi Windows asztal és az elkülönített --staging kezdőoldal."]
fn native_window() -> Result<()> {
    exercise(Mode::Staging)
}

#[test]
#[ignore = "Két folyamat, külön Windows-asztal és üres, ideiglenes felhasználói könyvtár."]
fn native_profile() -> Result<()> {
    ensure!(option_env!("GPT_BUNDLE").is_none());
    exercise(Mode::Profile)
}

#[test]
#[ignore = "A GPU kapcsoló mentése és a Windows-folyamat cseréje 1680 × 900-as natív ablakban."]
fn native_restart() -> Result<()> {
    ensure!(option_env!("GPT_BUNDLE").is_none());
    exercise(Mode::Restart)
}

#[test]
#[ignore = "Az elkészült egyfájlos program --staging ablakát vizsgálja."]
fn packaged_window() -> Result<()> {
    exercise(Mode::Packaged)
}

#[test]
#[ignore = "A kész EXE két példánya és GPU-újraindítása saját tesztprofillal, 1680 × 900-as ablakban."]
fn packaged_restart() -> Result<()> {
    exercise(Mode::PackagedRestart)
}

#[derive(PartialEq)]
enum Mode {
    Staging,
    Profile,
    Restart,
    Packaged,
    PackagedRestart,
}

// A módosított környezetet csak a CreateProcessW kapja meg. A tesztfolyamat
// és a többi próba rendszerváltozói érintetlenek maradnak.
fn environment(home: &Path) -> Vec<u16> {
    let mut vars: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            !matches!(
                k.to_string_lossy().to_ascii_uppercase().as_str(),
                "LOCALAPPDATA"
                    | "USERPROFILE"
                    | "APPDATA"
                    | "TMP"
                    | "TEMP"
                    | "GPTTRANSLATOR_RUNTIME_ID"
                    | "QT_QPA_PLATFORM"
                    | "QTWEBENGINE_CHROMIUM_FLAGS"
            )
        })
        .collect();
    for (key, sub) in [
        ("USERPROFILE", ""),
        ("LOCALAPPDATA", "Local"),
        ("APPDATA", "Roaming"),
        ("TMP", "Temp"),
        ("TEMP", "Temp"),
    ] {
        vars.push((key.into(), home.join(sub).into_os_string()));
    }
    vars.sort_by_cached_key(|(key, _)| key.to_string_lossy().to_uppercase());
    let mut block = Vec::new();
    for (k, v) in vars {
        block.extend(
            k.encode_wide()
                .chain([b'=' as u16])
                .chain(v.encode_wide())
                .chain([0]),
        );
    }
    block.push(0);
    block
}

fn exercise(mode: Mode) -> Result<()> {
    let restart = matches!(mode, Mode::Restart | Mode::PackagedRestart);
    let normal = mode == Mode::Profile || restart;
    let packaged = matches!(mode, Mode::Packaged | Mode::PackagedRestart);
    let home = tempfile::Builder::new()
        .prefix("GPTTranslator-ablak-")
        .tempdir()?;
    let root = home.path().join("Local/GPTTranslator");
    let old = home.path().join("Local/Gamer Translator");
    let temp = home.path().join("Temp");
    fs::create_dir(&temp)?;
    let runtime_dirs = || -> Result<Vec<_>> {
        let mut dirs = vec![];
        for item in fs::read_dir(&temp)? {
            let item = item?;
            if item
                .file_name()
                .to_string_lossy()
                .starts_with("GPTTranslator-")
                && item.path().join("gptqt.dll").exists()
            {
                dirs.push(item.path());
            }
        }
        Ok(dirs)
    };
    let mut options: serde_json::Value =
        serde_json::from_str(include_str!("../assets/defaults.json"))?;
    for key in [
        "monitoringEnabled",
        "webViewGpuAccelerationEnabled",
        "typeOutHotkeyEnabled",
        "screenClipHotkeyEnabled",
        "quickChatHotkeyEnabled",
        "nvidiaMouseLagFixEnabled",
        "copyResponseToClipboard",
    ] {
        ensure!(options[key].is_boolean());
        options[key] = false.into();
    }
    options["promptTemplate"] = "Próba – saját mintabeállítás".into();
    options["overlayOpacityPercent"] = 48.into();
    let settings =
        serde_json::json!({"settings": options, "lastTranslatedText":"Külön profil – Árvíztűrő"});
    if normal {
        fs::create_dir_all(&old)?;
        fs::write(old.join("settings.json"), serde_json::to_vec(&settings)?)?;
        if packaged {
            // A teszt közvetlenül egy új profilból indul. Az NVIDIA-funkciót
            // kikapcsoltuk, a mentési mappa helyén fájl is kizárja az írást.
            fs::create_dir_all(root.join("nvidia-compat"))?;
            fs::write(root.join("nvidia-compat/backups"), b"teszt")?;
            fs::write(root.join("settings.json"), serde_json::to_vec(&settings)?)?;
        }
    }
    let vars = environment(home.path());
    let deskname = format!("GPTTranslator-{}", uuid::Uuid::new_v4().simple());
    let mut desktop: Vec<_> = deskname.encode_utf16().chain([0]).collect();
    let exe = if packaged {
        std::env::var_os("GPT_TEST_BUNDLE").expect("Nincs megadva a GPT_TEST_BUNDLE.")
    } else {
        OsString::from(env!("CARGO_BIN_EXE_GPTTranslator"))
    };
    let filename: Vec<_> = exe.encode_wide().chain([0]).collect();
    let flags = if normal { "" } else { " --staging" };
    let cmd: Vec<_> = format!("\"{}\"{flags}", exe.to_string_lossy())
        .encode_utf16()
        .chain([0])
        .collect();
    unsafe {
        let d = Desktop(CreateDesktopW(
            desktop.as_ptr(),
            null(),
            null(),
            0,
            DESKTOP_CREATEWINDOW
                | DESKTOP_CREATEMENU
                | DESKTOP_READOBJECTS
                | DESKTOP_WRITEOBJECTS
                | DESKTOP_ENUMERATE,
            null(),
        ));
        ensure!(!d.0.is_null(), "{}", std::io::Error::last_os_error());
        let previous = GetThreadDesktop(GetCurrentThreadId());
        ensure!(
            SetThreadDesktop(d.0) != 0,
            "{}",
            std::io::Error::last_os_error()
        );
        struct Restore(HDESK);
        impl Drop for Restore {
            fn drop(&mut self) {
                unsafe {
                    SetThreadDesktop(self.0);
                }
            }
        }
        let _restore = Restore(previous);
        let si = STARTUPINFOW {
            cb: std::mem::size_of::<STARTUPINFOW>() as u32,
            lpDesktop: desktop.as_mut_ptr(),
            ..Default::default()
        };
        let launch = || -> Result<(Child, u32)> {
            let mut pi = PROCESS_INFORMATION::default();
            let mut cmd = cmd.clone();
            ensure!(
                CreateProcessW(
                    filename.as_ptr(),
                    cmd.as_mut_ptr(),
                    null(),
                    null(),
                    0,
                    CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
                    vars.as_ptr().cast(),
                    null(),
                    &si,
                    &mut pi
                ) != 0,
                "{}",
                std::io::Error::last_os_error()
            );
            CloseHandle(pi.hThread);
            Ok((Child(pi.hProcess), pi.dwProcessId))
        };
        let (mut child, pid) = launch()?;
        let mut state = Window {
            // A csomagolt programot az indító gyermeke jeleníti meg a saját asztalon.
            pid: if packaged { 0 } else { pid },
            title: if normal {
                "GPTTranslator"
            } else {
                "GPTTranslator – elkülönített teszt"
            },
            ..Default::default()
        };
        let end = Instant::now() + Duration::from_secs(30);
        while state.found.is_null() && Instant::now() < end {
            ensure!(
                WaitForSingleObject(child.0, 80) != WAIT_OBJECT_0,
                "A tesztablak induláskor leállt. Kód: {:#x}",
                exit_code(child.0)
            );
            EnumDesktopWindows(d.0, Some(find_window), (&mut state as *mut Window) as isize);
        }
        let mut window = state.found;
        ensure!(!window.is_null(), "A Windows-próbaablak hiányzik.");
        let mut first_ui = 0;
        ensure!(GetWindowThreadProcessId(window, &mut first_ui) != 0);
        state.pid = first_ui;
        let _package_ui = if packaged {
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                first_ui,
            );
            ensure!(!handle.is_null());
            Some(PackagedChild {
                process: Child(handle),
                desktop: d.0,
                window,
                pid: first_ui,
                title: state.title,
            })
        } else {
            None
        };
        let first_dirs = runtime_dirs()?;
        if packaged {
            ensure!(
                first_ui != pid && first_dirs.len() == 1,
                "A csomagolt futtatókörnyezet hiányzik."
            );
        }
        ensure!(WaitForSingleObject(child.0, 1200) != WAIT_OBJECT_0);
        let tested_profile = if normal {
            root.clone()
        } else {
            let test_profile = fs::read_dir(&temp)?
                .filter_map(|f| f.ok())
                .find(|f| {
                    f.file_name()
                        .to_string_lossy()
                        .starts_with("GPTTranslator-test-")
                })
                .ok_or_else(|| anyhow::anyhow!("A saját staging próbamappa hiányzik."))?;
            test_profile.path()
        };
        wait_for_browser(&tested_profile, first_ui, false)?;
        window = current_window(d.0, window, first_ui, state.title)?;
        let mut r = RECT::default();
        ensure!(GetClientRect(window, &mut r) != 0 && r.right > r.left && r.bottom > r.top);
        println!(
            "A tesztablak mérete {} × {} képpont.",
            r.right - r.left,
            r.bottom - r.top
        );
        for (command, minimized) in [(SW_MINIMIZE, true), (SW_RESTORE, false)] {
            window = current_window(d.0, window, first_ui, state.title)?;
            if normal && !minimized {
                ensure!(root.join("instance.lock").exists());
                let (second, _) = launch()?;
                ensure!(
                    WaitForSingleObject(second.0, 15000) == WAIT_OBJECT_0
                        && exit_code(second.0) == 0,
                    "A második példány nem adta át a vezérlést."
                );
            } else {
                ensure!(
                    ShowWindowAsync(window, command) != 0,
                    "A méretváltás sikertelen, {}. Ablak {}. Kód {:#x}.",
                    std::io::Error::last_os_error(),
                    IsWindow(window),
                    exit_code(child.0)
                );
            }
            let until = Instant::now() + Duration::from_secs(5);
            while (IsIconic(window) != 0) != minimized && Instant::now() < until {
                ensure!(WaitForSingleObject(child.0, 50) != WAIT_OBJECT_0);
                window = current_window(d.0, window, first_ui, state.title)?;
            }
            ensure!((IsIconic(window) != 0) == minimized);
        }
        window = current_window(d.0, window, first_ui, state.title)?;
        let mut final_ui = first_ui;
        if restart {
            ensure!(
                (r.right, r.bottom) == (1680, 900),
                "A natív ablak mérete eltér a referencia méretétől."
            );
            // Csak a saját próbaablak üzenetsorába írunk. A mutatót és az
            // aktív asztalt nem mozgatjuk. A pontok a 6.1-es elrendezéséi.
            for (x, y) in [(1348, 41), (80, 656), (1180, 838)] {
                ensure!(WaitForSingleObject(child.0, 360) != WAIT_OBJECT_0);
                window = current_window(d.0, window, first_ui, state.title)?;
                let point = (y << 16) | x;
                ensure!(PostMessageW(window, WM_MOUSEMOVE, 0, point) != 0);
                ensure!(PostMessageW(window, WM_LBUTTONDOWN, 1, point) != 0);
                ensure!(PostMessageW(window, WM_LBUTTONUP, 0, point) != 0);
            }
            ensure!(
                WaitForSingleObject(child.0, 15000) == WAIT_OBJECT_0 && exit_code(child.0) == 0,
                "A beállítás mentése után nem indult újra a tesztpéldány."
            );
            state.pid = 0;
            state.found = std::ptr::null_mut();
            let until = Instant::now() + Duration::from_secs(30);
            while state.found.is_null() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(60));
                EnumDesktopWindows(d.0, Some(find_window), (&mut state as *mut Window) as isize);
            }
            window = state.found;
            ensure!(!window.is_null(), "Az újraindult ablak hiányzik.");
            let mut next = 0;
            ensure!(GetWindowThreadProcessId(window, &mut next) != 0 && next != first_ui);
            final_ui = next;
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                0,
                next,
            );
            ensure!(!handle.is_null());
            child = Child(handle);
            ensure!(WaitForSingleObject(child.0, 1200) != WAIT_OBJECT_0);
            wait_for_browser(&root, next, true)?;
            window = current_window(d.0, window, next, state.title)?;
            if packaged {
                let new_dirs = runtime_dirs()?;
                ensure!(new_dirs.len() == 1 && new_dirs != first_dirs);
            }
            println!("A mentés után új folyamat nyitotta meg az alkalmazást.");
        }
        close_window(d.0, window, final_ui, state.title, child.0, &tested_profile)?;
        ensure!(
            exit_code(child.0) == 0,
            "A kilépés hibakódja {:#x}.",
            exit_code(child.0)
        );
        if packaged {
            let until = Instant::now() + Duration::from_secs(8);
            while !runtime_dirs()?.is_empty() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            ensure!(
                runtime_dirs()?.is_empty(),
                "A csomagolt futtatókörnyezet nem állt le."
            );
        }
        if normal {
            for path in [&root, &old] {
                ensure!(!path.join("instance.lock").exists());
                let doc: serde_json::Value =
                    serde_json::from_slice(&fs::read(path.join("settings.json"))?)?;
                ensure!(doc["lastTranslatedText"] == settings["lastTranslatedText"]);
                let mut expected = settings["settings"].clone();
                if restart && path == &root {
                    expected["webViewGpuAccelerationEnabled"] = true.into();
                }
                ensure!(doc["settings"] == expected);
            }
            ensure!(root.join("browser/storage").is_dir());
            if packaged {
                ensure!(fs::read(root.join("nvidia-compat/backups"))? == b"teszt");
                ensure!(fs::read_dir(root.join("nvidia-compat"))?.count() == 1);
            } else {
                ensure!(!root.join("nvidia-compat").exists());
            }
            let log = fs::read_to_string(root.join("logs/gpttranslator.jsonl"))?;
            if restart {
                ensure!(
                    log.matches("instance.primary_ready").count() == 2
                        && log.contains("settings.saved")
                );
            }
            ensure!(
                log.contains("instance.activation_received")
                    && log.contains("app.exit")
                    && !log.contains("browser.renderer_terminated")
                    && !log.contains("delivery.started")
                    && !log.contains("translation.started")
                    && !log.contains("Árvíztűrő")
                    && !log.contains("mintabeállítás")
                    && !log.contains("chatgpt.com")
            );
            println!("A második példány visszaállította az első ablakát, a két tesztprofil és a napló rendben.");
        } else {
            ensure!(!root.join("settings.json").exists());
        }
    }
    Ok(())
}
