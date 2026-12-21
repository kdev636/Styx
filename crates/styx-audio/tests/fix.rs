use styx_audio::doctor::parse_muted;
use styx_audio::{apply, is_debian_like, propose, Command, DoctorInputs, Fix, MutedControl, Outcome, Runner, Verify};

const UBUNTU: &str = "NAME=\"Ubuntu\"\nID=ubuntu\nID_LIKE=debian\n";
const FEDORA: &str = "NAME=\"Fedora Linux\"\nID=fedora\n";

/// Records every command; fails the Nth call when asked to.
struct FakeRunner {
    ran: Vec<String>,
    fail_on: Option<usize>,
}

impl Runner for FakeRunner {
    fn run(&mut self, cmd: &Command) -> Result<(), String> {
        let n = self.ran.len();
        self.ran.push(cmd.render());
        if self.fail_on == Some(n) {
            Err(format!("`{}` exited with 1", cmd.render()))
        } else {
            Ok(())
        }
    }
}

fn no_server() -> DoctorInputs {
    DoctorInputs { cards: styx_audio::parse_cards(" 0 [PCH ]: HDA-Intel - HDA Intel PCH\n"), ..Default::default() }
}

fn muted_master() -> DoctorInputs {
    DoctorInputs {
        sound_server_running: true,
        muted_controls: vec![MutedControl { card: 0, control: "Master".into() }],
        ..no_server()
    }
}

#[test]
fn server_fix_is_proposed_only_when_server_is_missing() {
    let ids: Vec<_> = propose(&no_server(), UBUNTU).iter().map(|f| f.id).collect();
    assert!(ids.contains(&"start-sound-server"));
    let running = DoctorInputs { sound_server_running: true, ..no_server() };
    assert!(!propose(&running, UBUNTU).iter().any(|f| f.id == "start-sound-server"));
}

#[test]
fn unmute_fix_is_proposed_only_for_muted_controls() {
    let fixes = propose(&muted_master(), UBUNTU);
    let unmute = fixes.iter().find(|f| f.id == "unmute-control").expect("unmute offered");
    assert_eq!(unmute.steps[0].render(), "amixer -c 0 sset Master unmute");
    assert_eq!(unmute.undo[0].render(), "amixer -c 0 sset Master mute");
    assert!(!propose(&no_server(), UBUNTU).iter().any(|f| f.id == "unmute-control"));
}

#[test]
fn firmware_fix_is_offered_only_on_debian_family() {
    let inputs = DoctorInputs {
        dmesg: vec!["sof-audio: firmware load failed".into()],
        ..no_server()
    };
    let ubuntu = propose(&inputs, UBUNTU);
    let fw = ubuntu.iter().find(|f| f.id == "install-firmware").expect("offered on ubuntu");
    assert!(fw.steps[0].root);
    assert!(!propose(&inputs, FEDORA).iter().any(|f| f.id == "install-firmware"));
    assert!(is_debian_like(UBUNTU) && !is_debian_like(FEDORA));
}

#[test]
fn nothing_runs_without_approval() {
    let fix = propose(&muted_master(), UBUNTU).remove(0);
    let mut r = FakeRunner { ran: vec![], fail_on: None };
    let out = apply(&fix, &mut r, false, &muted_master);
    assert_eq!(out, Outcome::Declined);
    assert!(r.ran.is_empty());
}

#[test]
fn approved_fix_runs_and_passes_verification() {
    let fix = propose(&muted_master(), UBUNTU).remove(0);
    let mut r = FakeRunner { ran: vec![], fail_on: None };
    let unmuted = || DoctorInputs { sound_server_running: true, ..no_server() };
    let out = apply(&fix, &mut r, true, &unmuted);
    assert_eq!(out, Outcome::Applied);
    assert_eq!(r.ran, vec!["amixer -c 0 sset Master unmute"]);
}

#[test]
fn failed_verification_rolls_back() {
    let fix = propose(&muted_master(), UBUNTU).remove(0);
    let mut r = FakeRunner { ran: vec![], fail_on: None };
    let out = apply(&fix, &mut r, true, &muted_master);
    assert!(matches!(out, Outcome::RolledBack { .. }));
    assert_eq!(r.ran, vec!["amixer -c 0 sset Master unmute", "amixer -c 0 sset Master mute"]);
}

#[test]
fn failed_step_is_reported_and_undone_when_it_ran() {
    let fix = Fix {
        id: "two-steps",
        title: "t".into(),
        reason: "r".into(),
        steps: vec![Command::user(&["a"]), Command::user(&["b"])],
        undo: vec![Command::user(&["undo-a"])],
        verify: Verify::SoundServerRunning,
    };
    let mut r = FakeRunner { ran: vec![], fail_on: Some(1) };
    let out = apply(&fix, &mut r, true, &muted_master);
    assert!(matches!(out, Outcome::Failed { .. }));
    assert_eq!(r.ran, vec!["a", "b", "undo-a"]);
}

#[test]
fn failure_on_first_step_undoes_nothing() {
    let fix = propose(&muted_master(), UBUNTU).remove(0);
    let mut r = FakeRunner { ran: vec![], fail_on: Some(0) };
    let out = apply(&fix, &mut r, true, &muted_master);
    assert!(matches!(out, Outcome::Failed { .. }));
    assert_eq!(r.ran, vec!["amixer -c 0 sset Master unmute"]);
}

#[test]
fn firmware_fix_reports_reboot_instead_of_guessing() {
    let fix = Fix {
        id: "install-firmware",
        title: "t".into(),
        reason: "r".into(),
        steps: vec![Command::root(&["apt-get", "install", "-y", "linux-firmware"])],
        undo: vec![],
        verify: Verify::RebootRequired,
    };
    let mut r = FakeRunner { ran: vec![], fail_on: None };
    assert_eq!(apply(&fix, &mut r, true, &no_server), Outcome::NeedsReboot);
    assert_eq!(r.ran, vec!["pkexec apt-get install -y linux-firmware"]);
}

#[test]
fn mixer_output_parsing() {
    assert!(parse_muted("  Front Left: Playback 0 [0%] [-30.00dB] [off]\n"));
    assert!(!parse_muted("  Front Left: Playback 87 [70%] [-10.00dB] [on]\n"));
}
