use styx_audio::{diagnose, parse_cards, Card, DoctorInputs, Level};

const CARDS: &str = " 0 [PCH            ]: HDA-Intel - HDA Intel PCH\n                      HDA Intel PCH at 0xa1200000 irq 33\n";

#[test]
fn parses_proc_asound_cards() {
    let cards = parse_cards(CARDS);
    assert_eq!(
        cards,
        vec![Card { index: 0, id: "PCH".into(), name: "HDA-Intel - HDA Intel PCH".into() }]
    );
}

#[test]
fn no_card_is_fatal_and_points_to_bios() {
    let r = diagnose(&DoctorInputs::default());
    assert!(r.is_fatal());
    let step = r.findings[0].next_step.as_deref().unwrap();
    assert!(step.contains("HD Audio"));
    assert!(step.contains("BIOS"));
}

#[test]
fn firmware_failure_in_kernel_log_is_flagged() {
    let r = diagnose(&DoctorInputs {
        cards: parse_cards(CARDS),
        dmesg: vec!["sof-audio-pci-intel-tgl: firmware load failed".into()],
        sound_server_running: true,
        ..Default::default()
});
    assert!(!r.is_fatal());
    let warn = r.findings.iter().find(|f| f.level == Level::Warn).unwrap();
    assert!(warn.next_step.as_deref().unwrap().contains("linux-firmware"));
}

#[test]
fn healthy_machine_has_no_warnings() {
    let r = diagnose(&DoctorInputs {
        cards: parse_cards(CARDS),
        dmesg: vec!["snd_hda_intel: probe ok".into()],
        sound_server_running: true,
        ..Default::default()
});
    assert!(!r.is_fatal());
    assert!(r.findings.iter().all(|f| f.level == Level::Ok));
}

#[test]
fn missing_sound_server_is_a_warning_with_a_step() {
    let r = diagnose(&DoctorInputs {
        cards: parse_cards(CARDS),
        dmesg: vec![],
        sound_server_running: false,
        ..Default::default()
});
    let warn = r.findings.iter().find(|f| f.level == Level::Warn).unwrap();
    assert!(warn.next_step.as_deref().unwrap().contains("pipewire"));
}

#[test]
fn muted_control_is_flagged_with_a_fix_pointer() {
    let r = diagnose(&DoctorInputs {
        cards: parse_cards(CARDS),
        dmesg: vec![],
        sound_server_running: true,
        muted_controls: vec![styx_audio::MutedControl { card: 0, control: "Master".into() }],
    });
    let warn = r.findings.iter().find(|f| f.level == Level::Warn).unwrap();
    assert!(warn.message.contains("Master"));
    assert!(warn.next_step.as_deref().unwrap().contains("styx fix audio"));
}
