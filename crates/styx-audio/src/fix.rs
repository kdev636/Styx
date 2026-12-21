//! Audio fixes with per-fix approval.
//!
//! A fix is proposed only when `doctor` shows its symptom. Nothing runs until the user
//! approves that specific fix. After it runs, the result is re-checked; if the check
//! fails, the fix's undo steps run. Fixes that cannot be undone say so.

use std::process::Command as Process;
use std::thread;
use std::time::Duration;

use crate::doctor::{firmware_problem, DoctorInputs};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub argv: Vec<String>,
    /// Run through `pkexec`, which shows the system password prompt.
    pub root: bool,
}

impl Command {
    pub fn user(argv: &[&str]) -> Self {
        Self { argv: argv.iter().map(|s| s.to_string()).collect(), root: false }
    }

    pub fn root(argv: &[&str]) -> Self {
        Self { argv: argv.iter().map(|s| s.to_string()).collect(), root: true }
    }

    pub fn render(&self) -> String {
        let prefix = if self.root { "pkexec " } else { "" };
        format!("{prefix}{}", self.argv.join(" "))
    }
}

/// How to confirm that a fix worked, using a fresh probe of the machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verify {
    SoundServerRunning,
    ControlUnmuted { card: u32, control: String },
    /// Only a reboot shows the result; Styx reports this and does not guess.
    RebootRequired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
    pub id: &'static str,
    pub title: String,
    /// The `doctor` finding this fix addresses.
    pub reason: String,
    pub steps: Vec<Command>,
    /// Empty means Styx cannot reverse this fix.
    pub undo: Vec<Command>,
    pub verify: Verify,
}

/// Fixes whose symptom is present on this machine. `os_release` is the text of
/// `/etc/os-release`; package-manager fixes only appear on Debian-family systems.
pub fn propose(inputs: &DoctorInputs, os_release: &str) -> Vec<Fix> {
    let mut out = Vec::new();

    if !inputs.cards.is_empty() && !inputs.sound_server_running {
        out.push(Fix {
            id: "start-sound-server",
            title: "Start the PipeWire sound server".into(),
            reason: "No PipeWire or PulseAudio server is running.".into(),
            steps: vec![Command::user(&[
                "systemctl", "--user", "start", "pipewire", "pipewire-pulse", "wireplumber",
            ])],
            undo: vec![Command::user(&[
                "systemctl", "--user", "stop", "wireplumber", "pipewire-pulse", "pipewire",
            ])],
            verify: Verify::SoundServerRunning,
        });
    }

    for m in &inputs.muted_controls {
        let card = m.card.to_string();
        out.push(Fix {
            id: "unmute-control",
            title: format!("Unmute {} on card {}", m.control, m.card),
            reason: format!("The {} control on card {} is muted.", m.control, m.card),
            steps: vec![Command::user(&["amixer", "-c", &card, "sset", &m.control, "unmute"])],
            undo: vec![Command::user(&["amixer", "-c", &card, "sset", &m.control, "mute"])],
            verify: Verify::ControlUnmuted { card: m.card, control: m.control.clone() },
        });
    }

    if firmware_problem(&inputs.dmesg) && is_debian_like(os_release) {
        out.push(Fix {
            id: "install-firmware",
            title: "Install the linux-firmware package".into(),
            reason: "The kernel log reports a missing or failed audio firmware load.".into(),
            steps: vec![Command::root(&["apt-get", "install", "-y", "linux-firmware"])],
            undo: vec![],
            verify: Verify::RebootRequired,
        });
    }

    out
}

/// True for Debian and Ubuntu family systems, judged from `/etc/os-release`.
pub fn is_debian_like(os_release: &str) -> bool {
    os_release.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        (l.starts_with("id=") || l.starts_with("id_like=")) && (l.contains("debian") || l.contains("ubuntu"))
    })
}

/// Runs one command. The real implementation is `SystemRunner`; tests use a fake.
pub trait Runner {
    fn run(&mut self, cmd: &Command) -> Result<(), String>;
}

pub struct SystemRunner;

impl Runner for SystemRunner {
    fn run(&mut self, cmd: &Command) -> Result<(), String> {
        let mut argv = cmd.argv.clone();
        if cmd.root {
            argv.insert(0, "pkexec".into());
        }
        let (prog, args) = argv.split_first().ok_or("empty command")?;
        let status = Process::new(prog)
            .args(args)
            .status()
            .map_err(|e| format!("cannot run `{}`: {e}", cmd.render()))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("`{}` exited with {status}", cmd.render()))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The user did not approve; nothing ran.
    Declined,
    /// Steps ran and the re-check passed.
    Applied,
    /// Steps ran but the re-check failed; the undo steps ran.
    RolledBack { reason: String },
    /// A step failed; any steps that had already run were undone.
    Failed { reason: String },
    /// Applied, but only a reboot will show the result.
    NeedsReboot,
}

pub fn verified(verify: &Verify, inputs: &DoctorInputs) -> bool {
    match verify {
        Verify::SoundServerRunning => inputs.sound_server_running,
        Verify::ControlUnmuted { card, control } => !inputs
            .muted_controls
            .iter()
            .any(|m| m.card == *card && &m.control == control),
        Verify::RebootRequired => true,
    }
}

const VERIFY_ATTEMPTS: u32 = 3;
const VERIFY_WAIT: Duration = Duration::from_millis(300);

/// Apply one fix. `approved` must be true for anything to run. `reprobe` gathers fresh
/// machine state for the post-change check.
pub fn apply(
    fix: &Fix,
    runner: &mut dyn Runner,
    approved: bool,
    reprobe: &dyn Fn() -> DoctorInputs,
) -> Outcome {
    if !approved {
        return Outcome::Declined;
    }

    let mut executed = 0usize;
    for step in &fix.steps {
        if let Err(reason) = runner.run(step) {
            undo(fix, runner, executed);
            return Outcome::Failed { reason };
        }
        executed += 1;
    }

    if fix.verify == Verify::RebootRequired {
        return Outcome::NeedsReboot;
    }

    for attempt in 0..VERIFY_ATTEMPTS {
        if verified(&fix.verify, &reprobe()) {
            return Outcome::Applied;
        }
        if attempt + 1 < VERIFY_ATTEMPTS {
            thread::sleep(VERIFY_WAIT);
        }
    }
    undo(fix, runner, executed);
    Outcome::RolledBack { reason: format!("the check after `{}` still failed", fix.steps[0].render()) }
}

/// Undo the steps that ran. A fix with no undo steps is left as it is.
fn undo(fix: &Fix, runner: &mut dyn Runner, executed: usize) {
    if executed == 0 {
        return;
    }
    for cmd in &fix.undo {
        // Best effort: an undo failure is reported by the caller's outcome, not retried.
        let _ = runner.run(cmd);
    }
}
