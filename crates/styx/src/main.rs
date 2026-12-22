mod playback;
mod window;

use std::cell::RefCell;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;

use gtk::gio;
use gtk::prelude::*;

use playback::Shared;

fn usage() -> ExitCode {
    eprintln!("usage:\n  styx play <file>\n  styx doctor audio [--tone]\n  styx fix audio");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["play", file] => play(PathBuf::from(file)),
        ["doctor", "audio"] => doctor(),
        ["doctor", "audio", "--tone"] => tone(),
        ["fix", "audio"] => fix_audio(),
        ["--version"] | ["version"] => {
            println!("styx {}", styx_core::version());
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

/// Play one second of a 440 Hz tone through the same output path video uses, without any
/// video. If this is silent, the fault is in the card or mixer, not in playback.
fn tone() -> ExitCode {
    let cards = styx_audio::hardware_card_indices();
    let mut out = match styx_audio::Output::open(48_000, 2, &cards) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("styx: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("playing 440 Hz for 1 second on {}", out.device());
    out.set_volume(0.3);
    let samples: Vec<f32> = (0..48_000)
        .flat_map(|i| {
            let v = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin();
            [v, v]
        })
        .collect();
    match out.write(&samples) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("styx: write failed: {e}");
            ExitCode::FAILURE
        }
    }
}

fn doctor() -> ExitCode {
    let report = styx_audio::diagnose(&styx_audio::gather());
    for f in &report.findings {
        let tag = match f.level {
            styx_audio::Level::Ok => "ok  ",
            styx_audio::Level::Warn => "warn",
            styx_audio::Level::Fail => "FAIL",
        };
        println!("[{tag}] {}", f.message);
        if let Some(step) = &f.next_step {
            println!("       next: {step}");
        }
    }
    if report.is_fatal() { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// Propose the fixes for the current symptoms, then ask about each one separately.
/// Nothing runs without a "y" for that fix; without a terminal, nothing runs at all.
fn fix_audio() -> ExitCode {
    use std::io::{self, BufRead, IsTerminal, Write};

    let inputs = styx_audio::gather();
    let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let fixes = styx_audio::propose(&inputs, &os_release);
    if fixes.is_empty() {
        println!("No audio fixes apply to this machine. `styx doctor audio` explains what it found.");
        return ExitCode::SUCCESS;
    }

    let interactive = io::stdin().is_terminal();
    let mut runner = styx_audio::SystemRunner;
    let mut failures = 0;
    for fix in &fixes {
        println!("\n{}\n  why:  {}", fix.title, fix.reason);
        for step in &fix.steps {
            println!("  runs: {}", step.render());
        }
        if fix.undo.is_empty() {
            println!("  undo: not reversible by Styx");
        } else {
            for u in &fix.undo {
                println!("  undo: {}", u.render());
            }
        }

        let approved = interactive && {
            print!("Apply this fix? [y/N] ");
            io::stdout().flush().ok();
            let mut line = String::new();
            io::stdin().lock().read_line(&mut line).map(|_| line.trim().eq_ignore_ascii_case("y")).unwrap_or(false)
        };
        if !interactive {
            println!("  (not a terminal: skipped; run `styx fix audio` in a terminal to approve)");
        }

        let outcome = styx_audio::apply(fix, &mut runner, approved, &styx_audio::gather);
        let line = match &outcome {
            styx_audio::Outcome::Declined => "declined".to_string(),
            styx_audio::Outcome::Applied => "applied and verified".to_string(),
            styx_audio::Outcome::NeedsReboot => "applied; reboot to confirm".to_string(),
            styx_audio::Outcome::RolledBack { reason } => format!("rolled back: {reason}"),
            styx_audio::Outcome::Failed { reason } => format!("failed: {reason}"),
        };
        if matches!(outcome, styx_audio::Outcome::RolledBack { .. } | styx_audio::Outcome::Failed { .. }) {
            failures += 1;
        }
        println!("  result: {line}");
        log_fix(fix.id, &line);
    }
    if failures > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

/// Append one line per fix decision to ~/.local/state/styx/fixes.log.
fn log_fix(id: &str, result: &str) {
    let Some(home) = std::env::var_os("HOME") else { return };
    let dir = PathBuf::from(home).join(".local/state/styx");
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("fixes.log")) {
        let _ = writeln!(f, "{secs} {id}: {result}");
    }
}

fn play(path: PathBuf) -> ExitCode {
    let shared = Shared::new();
    let (info, handles) = match playback::start(path.clone(), shared.clone()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("styx: {e}");
            return ExitCode::FAILURE;
        }
    };
    let title = format!(
        "Styx - {}",
        path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    );

    let app = gtk::Application::builder()
        .application_id("dev.styx.Styx")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    // GTK activates once; hand the decoded-stream handles to the window on that call.
    let payload = Rc::new(RefCell::new(Some((title, info, shared, handles))));
    app.connect_activate(move |app| {
        if let Some((title, info, shared, handles)) = payload.borrow_mut().take() {
            window::present(app, &title, info, shared, handles);
        }
    });

    let status = app.run_with_args::<&str>(&[]);
    if status.value() == 0 { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
