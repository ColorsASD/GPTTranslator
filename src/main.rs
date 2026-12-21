#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod app;
mod config;
mod delivery;
mod fields;
mod input;
mod log;
mod nvidia;
mod ocr;
mod runtime;
mod self_test;
mod ui;

use anyhow::Result;
use config::{Settings, Store};
use runtime::{Args, Qt, Runtime};
use serde_json::json;
use std::process::Command;

#[derive(PartialEq)]
enum Exit {
    Done,
    Restart,
    Nvidia,
}
fn run(args: &Args) -> Result<Exit> {
    let rt = Runtime::prepare()?;
    let qt = Qt::load(&rt)?;
    let isolated = args.isolated();
    let temp = if isolated {
        Some(
            tempfile::Builder::new()
                .prefix("GPTTranslator-test-")
                .tempdir()?,
        )
    } else {
        None
    };
    let (root, old) = if let Some(t) = &temp {
        (t.path().to_owned(), vec![])
    } else {
        config::profile_paths()?
    };
    if !isolated && !qt.prepare_profile(&root, &old)? {
        qt.app(&rt, &Settings::default(), false, false)?;
        qt.instance(&root, false)?;
        return Ok(Exit::Done);
    }
    let log = log::Log::start(&root);
    let mode = if args.report.is_some() {
        "self_test"
    } else if isolated {
        "staging"
    } else {
        "normal"
    };
    let mut resources = log::Resources::default();
    let mut fields = resources.snapshot(0);
    fields["mode"] = json!(mode);
    log.event("app.start", "", fields);
    let result = (|| -> Result<Exit> {
        if args.report.is_some() {
            self_test::run(args, &root, &rt, qt, &log)?;
            return Ok(Exit::Done);
        }
        let mut store = Store::open(&root).inspect_err(|_| {
            log.record(
                "ERROR",
                "settings.load_failed",
                "",
                json!({"reason":"read_failed"}),
            );
        })?;
        if store.recovered {
            log.record(
                "WARNING",
                "settings.load_failed",
                "",
                json!({"reason":"invalid_document"}),
            );
        }
        if isolated {
            store.set("settings", json!(Settings::isolated(false)))?;
        }
        let s = store.settings();
        if !isolated {
            if nvidia::apply(&root, s.nvidia_mouse_lag_fix_enabled, &log) && !args.restarted {
                log.event(
                    "nvidia.compatibility_restarted",
                    "",
                    json!({"changed":true,"verified":true}),
                );
                return Ok(Exit::Nvidia);
            }
            unsafe {
                windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(
                    runtime::wide("ColorsASD.GPTTranslator").as_ptr(),
                );
            }
        }
        qt.app(&rt, &s, false, args.staging_report.is_some())?;
        log.event("app.qt_ready", "", json!({}));
        if !isolated {
            qt.instance(&root, true)?;
            log.event("instance.primary_ready", "", json!({}));
        }
        let mut app = app::App::new(&qt, &log, store, &rt.path, isolated, false)?;
        log.event("app.window_ready", "", json!({"mode":mode}));
        if let Some(path) = &args.staging_report {
            self_test::staging(&mut app, path)?;
            return Ok(Exit::Done);
        }
        Ok(if app.run()? {
            Exit::Restart
        } else {
            Exit::Done
        })
    })();
    if result.is_err() {
        log.record(
            "ERROR",
            "app.startup_or_runtime_failed",
            "",
            json!({"mode":mode}),
        );
    }
    log.record(
        if result.is_ok() { "INFO" } else { "ERROR" },
        "app.exit",
        "",
        json!({"mode":mode,"code":i32::from(result.is_err())}),
    );
    log.event("diagnostics.session_stopped", "", json!({}));
    result
}
fn start() -> Result<bool> {
    let mut cli = Args::parse(std::env::args().skip(1))?;
    if let Some(ok) = runtime::launch()? {
        return Ok(ok);
    }
    let action = run(&cli)?;
    if action != Exit::Done {
        let mut command = Command::new(std::env::current_exe()?);
        if action == Exit::Nvidia {
            command.arg("--nvidia-compat-restarted");
        }
        if cli.staging {
            command.arg("--staging");
        }
        if let Err(e) = command.spawn() {
            if action != Exit::Nvidia {
                return Err(e.into());
            }
            cli.restarted = true;
            run(&cli)?;
        }
    }
    Ok(true)
}
fn main() -> std::process::ExitCode {
    match start() {
        Ok(true) => std::process::ExitCode::SUCCESS,
        Ok(false) => std::process::ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e:#}");
            if !std::env::args().any(|a| a.starts_with("--self-test") || a.starts_with("--staging"))
            {
                runtime::error_dialog(&format!("{e:#}"));
            }
            std::process::ExitCode::FAILURE
        }
    }
}
