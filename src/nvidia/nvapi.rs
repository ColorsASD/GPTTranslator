//! Az NVDRS V1 beállítás és a V4 alkalmazás ABI-ja. Csak a rendszer NVAPI könyvtárát töltjük be.
use super::{Profile, Session, BRAND, FORCE_OFF, VRR};
use anyhow::{ensure, Result};
use libloading::Library;
use std::ffi::{c_void, OsString};
use std::mem::size_of;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;

type Text = [u16; 2048];
type Handle = *mut c_void;
#[repr(C)]
struct Description {
    version: u32,
    name: Text,
    gpu: u32,
    predefined: u32,
    applications: u32,
    settings: u32,
}
#[repr(C)]
struct Application {
    version: u32,
    predefined: u32,
    app: Text,
    friendly: Text,
    launcher: Text,
    folder: Text,
    flags: u32,
    command: Text,
}
#[repr(C)]
struct Setting {
    version: u32,
    name: Text,
    id: u32,
    kind: u32,
    location: u32,
    predefined: u32,
    valid: u32,
    // A legnagyobb uniós tag 4 bájt hossz és 4096 bájt adat, négybájtos igazítással.
    default: [u32; 1025],
    current: [u32; 1025],
}
const _: () = assert!(
    size_of::<Setting>() == 12320
        && size_of::<Application>() == 20492
        && size_of::<Description>() == 4116
);
macro_rules! init{
    ($kind:ty,$v:literal)=>{{
        // A fenti három C-struktúra csak egész számokat és rögzített méretű tömböket tartalmaz.
        let mut item:$kind=unsafe{std::mem::zeroed()};
        item.version=size_of::<$kind>() as u32 | ($v<<16);
        item
    }};
}
fn encode(s: &str) -> Result<Text> {
    let mut buffer = [0; 2048];
    ensure!(
        !s.contains('\0') && s.encode_utf16().count() < buffer.len(),
        "Érvénytelen NVAPI szöveg."
    );
    for (out, ch) in buffer.iter_mut().zip(s.encode_utf16()) {
        *out = ch;
    }
    Ok(buffer)
}
fn decode(s: &Text) -> Result<String> {
    Ok(String::from_utf16(
        &s[..s.iter().position(|v| *v == 0).unwrap_or(s.len())],
    )?)
}
impl Setting {
    fn force_off(&self) -> bool {
        self.id == VRR && self.kind == 0 && self.current[0] == FORCE_OFF
    }
    fn local(&self) -> bool {
        self.force_off() && self.location == 0 && self.predefined == 0
    }
}
#[derive(Debug)]
struct Status(i32);
impl std::fmt::Display for Status {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NVAPI ({})", self.0)
    }
}
impl std::error::Error for Status {}
fn check(code: i32) -> Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(Status(code).into())
    }
}
pub(super) fn error_code(err: &anyhow::Error) -> i32 {
    err.downcast_ref::<Status>().map_or(-1, |s| s.0)
}

// Az azonosító és a függvény típusa minden híváshoz együtt szerepel.
macro_rules! api{
    ($($name:ident:$id:literal($($arg:ty),*)),* $(,)?)=>{
        struct Api{
            $($name:unsafe extern "C" fn($($arg),*)->i32,)*
            _dll:Library
        }
        impl Api{
            fn load(dll:Library)->Result<Self>{
                // A nvapi_QueryInterface mutatói a DLL felszabadításáig érvényesek.
                unsafe{
                    let query=*dll.get::<unsafe extern "C" fn(u32)->Handle>(b"nvapi_QueryInterface\0")?;
                    Ok(Self{$($name:{
                        let ptr=query($id);
                        if ptr.is_null(){return Err(Status(-3).into());}
                        std::mem::transmute::<Handle,unsafe extern "C" fn($($arg),*)->i32>(ptr)
                    },)*_dll:dll})
                }
            }
        }
    };
}
api! {
    initialize:0x0150E828(),unload:0xD22BDD7E(),
    devices:0xE5AC921F(*mut Handle,*mut u32),
    session:0x0694D52E(*mut Handle),destroy:0xDAD9CFF8(Handle),
    load_settings:0x375DBD6B(Handle),save:0xFCBC7E14(Handle),
    by_name:0x7E4A9A0B(Handle,*mut u16,*mut Handle),
    by_app:0xEEE566B2(Handle,*mut u16,*mut Handle,*mut Application),
    description:0x61CD6FD6(Handle,Handle,*mut Description),
    get_setting:0x73BF8338(Handle,Handle,u32,*mut Setting),
    list_apps:0x7FA2173A(Handle,Handle,u32,*mut u32,*mut Application),
    list_settings:0xAE3039DA(Handle,Handle,u32,*mut u32,*mut Setting),
    create:0xCC176068(Handle,*mut Description,*mut Handle),
    create_app:0x4347A9DE(Handle,Handle,*mut Application),
    set:0x577DD202(Handle,Handle,*mut Setting),
    delete:0x17093206(Handle,Handle),
}
pub(super) struct Driver {
    api: Api,
    handle: Handle,
}
impl Driver {
    pub(super) fn open() -> Result<Self> {
        let mut dir = vec![0; 32768];
        let n = unsafe { GetSystemDirectoryW(dir.as_mut_ptr(), dir.len() as u32) } as usize;
        ensure!(
            n > 0 && n < dir.len(),
            "A Windows rendszermappája nem érhető el."
        );
        let path = PathBuf::from(OsString::from_wide(&dir[..n])).join("nvapi64.dll");
        if !path.is_file() {
            return Err(Status(-2).into());
        }
        let api = Api::load(unsafe { Library::new(path)? })?;
        unsafe {
            check((api.initialize)())?;
            let mut s = Self {
                api,
                handle: null_mut(),
            };
            let mut list = [null_mut(); 64];
            let mut count = 0;
            check((s.api.devices)(list.as_mut_ptr(), &mut count))?;
            if count == 0 {
                return Err(Status(-6).into());
            }
            check((s.api.session)(&mut s.handle))?;
            ensure!(!s.handle.is_null(), "Hiányzó NVAPI munkamenet.");
            check((s.api.load_settings)(s.handle))?;
            Ok(s)
        }
    }
    fn get(&self, handle: Handle) -> Result<Option<Profile>> {
        ensure!(!handle.is_null(), "Érvénytelen NVIDIA-profil.");
        let mut desc = init!(Description, 1);
        let mut value = init!(Setting, 1);
        unsafe {
            check((self.api.description)(self.handle, handle, &mut desc))?;
        }
        let status = unsafe { (self.api.get_setting)(self.handle, handle, VRR, &mut value) };
        if status != -160 {
            check(status)?;
        }
        let mut profile = Profile {
            handle: handle as usize,
            name: decode(&desc.name)?,
            force_off: status == 0 && value.force_off(),
            exclusive: None,
        };
        if desc.predefined == 0
            && desc.applications == 1
            && desc.settings == 1
            && status == 0
            && value.local()
        {
            let mut app = init!(Application, 4);
            let mut setting = init!(Setting, 1);
            let (mut count, mut settings) = (1, 1);
            unsafe {
                check((self.api.list_apps)(
                    self.handle,
                    handle,
                    0,
                    &mut count,
                    &mut app,
                ))?;
                check((self.api.list_settings)(
                    self.handle,
                    handle,
                    0,
                    &mut settings,
                    &mut setting,
                ))?;
            }
            if count == 1
                && settings == 1
                && setting.local()
                && app.flags == 0
                && app.predefined == 0
                && app.launcher[0] == 0
                && app.folder[0] == 0
                && app.command[0] == 0
            {
                profile.exclusive = Some((decode(&app.app)?, decode(&app.friendly)?));
            }
        }
        Ok(Some(profile))
    }
}
impl Drop for Driver {
    fn drop(&mut self) {
        unsafe {
            if !self.handle.is_null() {
                (self.api.destroy)(self.handle);
            }
            (self.api.unload)();
        }
    }
}
impl Session for Driver {
    fn application(&mut self, exe: &str) -> Result<Option<Profile>> {
        let mut h = null_mut();
        let mut app = init!(Application, 4);
        let status =
            unsafe { (self.api.by_app)(self.handle, encode(exe)?.as_mut_ptr(), &mut h, &mut app) };
        if status == -166 {
            return Ok(None);
        }
        check(status)?;
        self.get(h)
    }
    fn profile(&mut self, name: &str) -> Result<Option<Profile>> {
        let mut h = null_mut();
        let status = unsafe { (self.api.by_name)(self.handle, encode(name)?.as_mut_ptr(), &mut h) };
        if status == -163 {
            return Ok(None);
        }
        check(status)?;
        self.get(h)
    }
    fn create(&mut self, name: &str, exe: &str) -> Result<()> {
        let mut h = null_mut();
        let mut desc = init!(Description, 1);
        desc.name = encode(name)?;
        let mut app = init!(Application, 4);
        app.app = encode(exe)?;
        app.friendly = encode(BRAND)?;
        let mut v = init!(Setting, 1);
        v.id = VRR;
        v.current[0] = FORCE_OFF;
        unsafe {
            check((self.api.create)(self.handle, &mut desc, &mut h))?;
            ensure!(!h.is_null(), "Az NVIDIA-profil létrehozása sikertelen.");
            check((self.api.create_app)(self.handle, h, &mut app))?;
            check((self.api.set)(self.handle, h, &mut v))
        }
    }
    fn delete(&mut self, profile: &Profile) -> Result<()> {
        unsafe { check((self.api.delete)(self.handle, profile.handle as Handle)) }
    }
    fn save(&mut self) -> Result<()> {
        unsafe { check((self.api.save)(self.handle)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_and_strings() {
        assert_eq!(init!(Application, 4).version, 0x4500c);
        assert_eq!(init!(Setting, 1).version, 0x13020);
        for s in ["", "Ékezet 😁", "x".repeat(2047).as_str()] {
            assert_eq!(decode(&encode(s).unwrap()).unwrap(), s);
        }
        assert!(encode("a\0b").is_err());
        assert!(encode(&"a".repeat(2048)).is_err());
    }
    #[test]
    fn unsupported_codes() {
        for code in [-2, -3, -6, -104] {
            assert_eq!(
                super::super::Status::error(check(code).unwrap_err()).state,
                "unsupported"
            );
        }
        assert_eq!(
            super::super::Status::error(check(-1).unwrap_err()).state,
            "failed"
        );
    }
}
