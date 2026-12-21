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
    eprintln!("usage:\n  styx play <file>\n  styx doctor audio");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["play", file] => play(PathBuf::from(file)),
        ["doctor", "audio"] => doctor(),
        ["--version"] | ["version"] => {
            println!("styx {}", styx_core::version());
            ExitCode::SUCCESS
        }
        _ => usage(),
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
