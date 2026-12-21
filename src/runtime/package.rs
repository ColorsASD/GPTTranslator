//! Az EXE erőforrásként hordozza a Qt-t és a natív OCR-függőségeket.
//! Az indító csak a főfolyamat kilépése után törli a saját ideiglenes könyvtárát,
//! amikor a Windows már feloldotta a WebEngine és az ONNX betöltött DLL-jeit.
use crate::config::{hash, id, ordinary};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Cursor};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::null_mut;
use std::time::Duration;
use windows_sys::Win32::System::LibraryLoader::*;

const CHILD: &str = "GPTTRANSLATOR_RUNTIME_ID";
const MANIFEST: &str = include_str!(concat!(env!("OUT_DIR"), "/runtime.json"));
const DIGEST: Option<&str> = option_env!("GPT_BUNDLE");
pub const BUNDLED: bool = DIGEST.is_some();
fn resource(id: u16, kind: u16) -> Result<&'static [u8]> {
    // Az EXE RCDATA erőforrása a folyamat végéig a betöltött modulhoz tartozik.
    unsafe {
        let r = FindResourceW(
            null_mut(),
            std::ptr::without_provenance(id.into()),
            std::ptr::without_provenance(kind.into()),
        );
        ensure!(
            !r.is_null(),
            "A Windows-erőforrás nem található ({kind}/{id})."
        );
        let len = SizeofResource(null_mut(), r);
        let data = LoadResource(null_mut(), r);
        ensure!(!data.is_null() && len > 0, "A Windows-erőforrás üres.");
        let bytes = LockResource(data);
        ensure!(!bytes.is_null(), "A programcsomag nem olvasható.");
        Ok(std::slice::from_raw_parts(bytes.cast(), len as usize))
    }
}
/// A Windows az ICO egyes méreteit külön erőforrásként tárolja. Az eredeti
/// fájlt a csoportból állítjuk össze, a Windows ikon-gyorsítótárától függetlenül.
fn icon() -> Result<Vec<u8>> {
    let group = resource(1, 14)?;
    ensure!(
        group.len() >= 6 && group[..4] == [0, 0, 1, 0],
        "Érvénytelen ikoncsoport."
    );
    let count = u16::from_le_bytes([group[4], group[5]]) as usize;
    ensure!(
        count > 0 && group.len() == 6 + count * 14,
        "Hiányos ikoncsoport."
    );
    let mut ico = group[..6].to_vec();
    let mut images = Vec::new();
    for item in group[6..].as_chunks::<14>().0 {
        let id = u16::from_le_bytes([item[12], item[13]]);
        let image = resource(id, 3)?;
        ensure!(
            item[8..12] == (image.len() as u32).to_le_bytes(),
            "Eltérő ikonméret."
        );
        // Az rc.exe a PNG-t tartalmazó forrásikon 0 értékű wPlanes
        // mezőjét 1-re állítja. A képadathoz és a többi mezőhöz nem nyúl.
        ensure!(item[4..6] == [1, 0], "Érvénytelen ikonsík.");
        ico.extend_from_slice(&item[..4]);
        ico.extend_from_slice(&[0, 0]);
        ico.extend_from_slice(&item[6..12]);
        let offset = u32::try_from(6 + count * 16 + images.len())?;
        ico.extend_from_slice(&offset.to_le_bytes());
        images.extend_from_slice(image);
    }
    ico.extend_from_slice(&images);
    Ok(ico)
}
pub fn package_evidence() -> Result<serde_json::Value> {
    let runtime: BTreeMap<String, String> = serde_json::from_str(MANIFEST)?;
    Ok(serde_json::json!({"archiveSha256":DIGEST,"iconSha256":hash(&icon()?),"runtime":runtime}))
}
fn extract(bytes: &[u8], expected: &str, dir: &Path) -> Result<()> {
    ensure!(
        hash(bytes) == expected,
        "Az EXE csomagja hiányos vagy sérült."
    );
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    for i in 0..archive.len() {
        let mut item = archive.by_index(i)?;
        let path = dir.join(item.enclosed_name().context("Érvénytelen csomagútvonal.")?);
        ensure!(!item.is_symlink(), "A csomag hivatkozást tartalmaz.");
        if item.is_dir() {
            fs::create_dir_all(path)?;
            continue;
        }
        fs::create_dir_all(path.parent().unwrap())?;
        let mut out = File::create_new(path)?;
        io::copy(&mut item, &mut out)?;
    }
    Ok(())
}
pub fn launch() -> Result<Option<bool>> {
    let Some(expected) = DIGEST else {
        return Ok(None);
    };
    if std::env::var_os(CHILD).is_some_and(|id| !id.is_empty()) {
        return Ok(None);
    }
    let nonce = id();
    let name = format!("GPTTranslator-{nonce}");
    let temp = tempfile::Builder::new()
        .prefix(&name)
        .rand_bytes(0)
        .tempdir()?;
    extract(resource(2, 10)?, expected, temp.path())?;
    let result = Command::new(std::env::current_exe()?)
        .args(std::env::args_os().skip(1))
        .env(CHILD, nonce)
        .status()?;
    // A renderer külön folyamat, a lezárása a főablaknál egy kicsit hosszabb lehet.
    for _ in 0..40 {
        if fs::remove_dir_all(temp.path()).is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(75));
    }
    Ok(Some(result.success()))
}
fn verify(
    root: &Path,
    dir: &Path,
    manifest: &mut BTreeMap<String, String>,
    locked: &mut Vec<File>,
) -> Result<()> {
    ensure!(ordinary(dir)?, "Hiányzik a futtatókörnyezet.");
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        ensure!(ordinary(&path)?, "A futtatókörnyezet megváltozott.");
        let relative = path
            .strip_prefix(root)?
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            ensure!(
                manifest
                    .keys()
                    .any(|k| k.starts_with(&format!("{relative}/"))),
                "Ismeretlen csomagkönyvtár."
            );
            verify(root, &path, manifest, locked)?;
        } else {
            let expected = manifest
                .remove(&relative)
                .context("Ismeretlen fájl a futtatókörnyezetben.")?;
            let file = OpenOptions::new().read(true).share_mode(1).open(&path)?;
            let mut reader = BufReader::with_capacity(256 * 1024, file);
            let mut sha = Sha256::new();
            io::copy(&mut reader, &mut sha)?;
            ensure!(
                format!("{:x}", sha.finalize()) == expected,
                "Sérült fájl a futtatókörnyezetben."
            );
            locked.push(reader.into_inner());
        }
    }
    Ok(())
}
pub fn open() -> Result<(PathBuf, Vec<File>)> {
    if !BUNDLED {
        let path = std::env::var_os("GPT_RUNTIME")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("build/runtime"));
        return Ok((std::path::absolute(path)?, vec![]));
    }
    let nonce = std::env::var(CHILD)?;
    std::env::remove_var(CHILD);
    ensure!(
        nonce.len() == 32 && nonce.bytes().all(|c| c.is_ascii_hexdigit()),
        "Hibás futtatókörnyezet-azonosító."
    );
    let path = std::env::temp_dir().join(format!("GPTTranslator-{nonce}"));
    let mut manifest: BTreeMap<String, String> = serde_json::from_str(MANIFEST)?;
    ensure!(manifest.contains_key("gptqt.dll"), "Hiányos csomagjegyzék.");
    let mut files = vec![];
    verify(&path, &path, &mut manifest, &mut files)?;
    ensure!(manifest.is_empty(), "A csomagból fájlok hiányoznak.");
    Ok((path, files))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn archive(name: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"native").unwrap();
        zip.finish().unwrap().into_inner()
    }
    #[test]
    fn check_archive_before_extraction() {
        let dir = tempfile::tempdir().unwrap();
        let data = archive("plugins/one.dll");
        assert!(extract(&data, "broken", dir.path()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
        let traversal = archive("../escape.dll");
        assert!(extract(&traversal, &hash(&traversal), dir.path()).is_err());
        extract(&data, &hash(&data), dir.path()).unwrap();
        let p = dir.path().join("plugins/one.dll");
        assert_eq!(fs::read(&p).unwrap(), b"native");
        let manifest = BTreeMap::from([("plugins/one.dll".to_string(), hash(b"native"))]);
        let mut files = vec![];
        verify(dir.path(), dir.path(), &mut manifest.clone(), &mut files).unwrap();
        assert!(fs::write(&p, "x").is_err());
        drop(files);
        fs::write(&p, "x").unwrap();
        assert!(verify(dir.path(), dir.path(), &mut manifest.clone(), &mut vec![]).is_err());
        fs::write(&p, "native").unwrap();
        fs::write(dir.path().join("extra.dll"), "x").unwrap();
        assert!(verify(dir.path(), dir.path(), &mut manifest.clone(), &mut vec![]).is_err());
    }
}
