//! Az önálló naplóolvasó csak a mintaadatokhoz fér hozzá.
use std::{fs, path::Path, process::Command};

fn invoke(root: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_read-diagnostics"))
        .current_dir(root)
        .env("LOCALAPPDATA", root)
        .env("USERPROFILE", root)
        .args(args)
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}
#[test]
fn no_profile_or_private_directory_in_error_messages() {
    let temp = tempfile::tempdir().unwrap();
    for (args, expected) in [
        (vec![], 1),
        (vec!["--log-dir", "Személyes mappa"], 1),
        (vec!["--request-id", "Személyes adat"], 2),
        (vec!["--last", "0"], 2),
        (vec!["--help"], 0),
    ] {
        let (code, out, err) = invoke(temp.path(), &args);
        assert_eq!(code, expected);
        assert!(!format!("{out}{err}").contains("Személyes"));
        assert!(!err.contains(temp.path().to_str().unwrap()));
    }
    assert_eq!(temp.path().read_dir().unwrap().count(), 0);
}
#[test]
fn legacy_timeline_and_summary_are_read_only() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("Árvíz – minta");
    fs::create_dir(&dir).unwrap();
    let id = "abcd1234abcd1234abcd1234abcd1234";
    let args = [
        "--log-dir",
        "Árvíz – minta",
        "--level",
        "error",
        "--request-id",
        &id.to_uppercase(),
    ];
    let data: Vec<_> = [
        ("gpttranslator.migrated-001.jsonl", "ERROR"),
        ("gamer-translator.jsonl", "INFO"),
        ("gpttranslator.jsonl.1", "CRITICAL"),
        ("gpttranslator.jsonl", "ERROR"),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (file, level))| {
        let record = serde_json::json!({"event":format!("step.{i}"), "level":level, "request_id":id,
            "timestamp":"2026-01-01T10:00:00Z", "message":"Bizalmas adat", "url":"https://example.invalid"});
        let path = dir.join(file);
        let bytes = format!("{record}\n{{Bizalmas\n").into_bytes();
        fs::write(&path, &bytes).unwrap();
        (path, bytes)
    })
    .collect();
    let (code, out, err) = invoke(temp.path(), &args);
    assert_eq!(code, 0);
    assert!(!err.contains("Bizalmas") && err.contains("4."));
    assert!(!out.contains("Bizalmas") && !out.contains("example.invalid"));
    assert_eq!(out.lines().count(), 3);
    for (line, name) in out.lines().zip(["step.0", "step.2", "step.3"]) {
        assert!(line.contains(name) && line.contains(id));
    }
    let mut summary = args.to_vec();
    summary.extend(["--last", "1", "--summary"]);
    let (code, out, _) = invoke(temp.path(), &summary);
    assert_eq!(code, 0);
    assert!(
        out.contains("Események: 3")
            && out.contains("Kérések: 1")
            && out.contains("(ERROR/CRITICAL): 3")
    );
    for (path, expected) in data {
        assert_eq!(fs::read(path).unwrap(), expected);
    }
    assert_eq!(dir.read_dir().unwrap().count(), 4);
    assert_eq!(temp.path().read_dir().unwrap().count(), 1);
}
