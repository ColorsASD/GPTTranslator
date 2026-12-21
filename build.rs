use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=native/app.rc");
    println!("cargo:rerun-if-changed=gpttranslator/assets/icon.ico");
    println!("cargo:rerun-if-env-changed=GPT_PACKAGE");
    println!("cargo:rerun-if-env-changed=GPT_ARCHIVE_HASH");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let manifest = out.join("runtime.json");
    let mut rc = fs::read_to_string("native/app.rc").unwrap();
    if let Some(dir) = env::var_os("GPT_PACKAGE").filter(|dir| !dir.is_empty()) {
        let base = PathBuf::from(dir);
        let zip = base.join("runtime.zip");
        let files = base.join("runtime.json");
        let digest =
            env::var("GPT_ARCHIVE_HASH").expect("Hiányzik a futtatókörnyezet ellenőrzőösszege.");
        assert!(digest.len() == 64 && digest.bytes().all(|c| c.is_ascii_hexdigit()));
        println!("cargo:rerun-if-changed={}", zip.display());
        println!("cargo:rerun-if-changed={}", files.display());
        println!("cargo:rustc-env=GPT_BUNDLE={digest}");
        fs::copy(files, manifest).unwrap();
        let path = zip.to_str().unwrap().replace('\\', "/");
        rc.push_str(&format!("\n2 RCDATA \"{path}\"\n"));
    } else {
        fs::write(manifest, "{}").unwrap();
    }
    let script = out.join("app.rc");
    let resource = out.join("app.res");
    fs::write(&script, rc).unwrap();
    let status = Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&resource)
        .arg(script)
        .status()
        .expect("A Windows SDK rc.exe programja nem található.");
    assert!(
        status.success(),
        "Az ikon, a csomag és a verzióadatok fordítása sikertelen."
    );
    println!(
        "cargo:rustc-link-arg-bin=GPTTranslator={}",
        resource.display()
    );
}
