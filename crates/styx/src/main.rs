mod playback;
mod window;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use winit::event_loop::EventLoop;

use playback::Shared;
use window::App;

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
    let event_loop = match EventLoop::new() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("styx: no display available: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut app = App::new(title, info, Arc::clone(&shared), handles);
    match event_loop.run_app(&mut app) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("styx: {e}");
            ExitCode::FAILURE
        }
    }
}
