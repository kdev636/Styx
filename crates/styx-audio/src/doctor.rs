//! `styx doctor audio`: explains why sound is missing, using only data the machine
//! already exposes (ALSA card list, kernel log, running sound server).

use std::fs;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub index: u32,
    pub id: String,
    pub name: String,
}

/// A mixer control that is switched off (`[off]` in `amixer`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutedControl {
    pub card: u32,
    pub control: String,
}

#[derive(Debug, Default)]
pub struct DoctorInputs {
    pub cards: Vec<Card>,
    pub dmesg: Vec<String>,
    pub sound_server_running: bool,
    pub muted_controls: Vec<MutedControl>,
}

/// Mixer controls Styx checks for mute state.
pub const CHECKED_CONTROLS: &[&str] = &["Master", "Headphone", "Speaker"];

/// True when the kernel log shows an audio firmware load that failed or is missing.
pub fn firmware_problem(dmesg: &[String]) -> bool {
    dmesg.iter().any(|l| {
        let l = l.to_ascii_lowercase();
        (l.contains("sof") || l.contains("firmware"))
            && (l.contains("failed") || l.contains("not found") || l.contains("error"))
    })
}

/// True when `amixer get` output shows the control switched off.
pub fn parse_muted(amixer_output: &str) -> bool {
    amixer_output.contains("[off]")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub level: Level,
    pub message: String,
    pub next_step: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
}

impl Report {
    /// True when no card is present at all; the CLI exits nonzero in that case.
    pub fn is_fatal(&self) -> bool {
        self.findings.iter().any(|f| f.level == Level::Fail)
    }
}

/// Parse `/proc/asound/cards`, e.g. ` 0 [PCH            ]: HDA-Intel - HDA Intel PCH`.
pub fn parse_cards(text: &str) -> Vec<Card> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim_start();
            let (idx, rest) = line.split_once(' ')?;
            let index: u32 = idx.parse().ok()?;
            let open = rest.find('[')?;
            let close = rest.find(']')?;
            let id = rest[open + 1..close].trim().to_string();
            let name = rest[close + 1..].trim_start_matches(':').trim().to_string();
            Some(Card { index, id, name })
        })
        .collect()
}

/// Turn gathered facts into findings and a concrete next step for each problem.
pub fn diagnose(inputs: &DoctorInputs) -> Report {
    let mut findings = Vec::new();

    if inputs.cards.is_empty() {
        findings.push(Finding {
            level: Level::Fail,
            message: "No sound card is visible to Linux.".into(),
            next_step: Some(
                "Enable the HD Audio controller in the BIOS (Advanced, onboard devices), \
                 then reboot. If it is already enabled, run `lspci -nnk | grep -iA3 audio` \
                 and report the output."
                    .into(),
            ),
        });
        return Report { findings };
    }

    for c in &inputs.cards {
        findings.push(Finding {
            level: Level::Ok,
            message: format!("Sound card {}: {} ({})", c.index, c.name, c.id),
            next_step: None,
        });
    }

    if firmware_problem(&inputs.dmesg) {
        findings.push(Finding {
            level: Level::Warn,
            message: "The kernel log reports a missing or failed audio firmware load.".into(),
            next_step: Some(
                "Install the linux-firmware package for your distribution, then reboot.".into(),
            ),
        });
    }

    for m in &inputs.muted_controls {
        findings.push(Finding {
            level: Level::Warn,
            message: format!("The {} control on card {} is muted.", m.control, m.card),
            next_step: Some("Run `styx fix audio` to unmute it, after you approve the change.".into()),
        });
    }

    if !inputs.sound_server_running {
        findings.push(Finding {
            level: Level::Warn,
            message: "No PipeWire or PulseAudio server is running.".into(),
            next_step: Some(
                "Start it with `systemctl --user start pipewire wireplumber`, or let Styx \
                 use the card directly."
                    .into(),
            ),
        });
    }

    Report { findings }
}

/// Read the live machine. Missing tools or files produce empty inputs, not errors.
pub fn gather() -> DoctorInputs {
    let cards = fs::read_to_string("/proc/asound/cards")
        .map(|t| parse_cards(&t))
        .unwrap_or_default();
    let dmesg = Command::new("dmesg")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::to_string).collect())
        .unwrap_or_default();
    let muted_controls: Vec<MutedControl> = cards
        .iter()
        .flat_map(|c| CHECKED_CONTROLS.iter().map(move |ctl| (c.index, *ctl)))
        .filter(|(card, ctl)| {
            Command::new("amixer")
                .args(["-c", &card.to_string(), "get", ctl])
                .output()
                .map(|o| parse_muted(&String::from_utf8_lossy(&o.stdout)))
                .unwrap_or(false)
        })
        .map(|(card, ctl)| MutedControl { card, control: ctl.to_string() })
        .collect();
    let sound_server_running = ["pipewire", "pulseaudio"].iter().any(|p| {
        Command::new("pgrep")
            .args(["-x", p])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    });
    DoctorInputs { cards, dmesg, sound_server_running, muted_controls }
}
