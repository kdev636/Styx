use styx_audio::{candidates, quirks_for, Output, QUIRKS};

#[test]
fn fallback_order_is_server_then_default_then_hardware() {
    assert_eq!(
        candidates(&[0, 2]),
        vec!["pipewire", "pulse", "default", "hw:0", "hw:2"]
    );
}

#[test]
fn quirk_table_is_empty_until_diagnostics_justify_entries() {
    assert!(QUIRKS.is_empty());
    assert!(quirks_for("PCH").is_none());
}

#[test]
fn null_device_accepts_writes() {
    let mut out = Output::open_device("null", 48_000, 2).expect("null device");
    out.set_volume(0.5);
    out.write(&vec![0.1_f32; 48_000 * 2 / 10]).expect("write to null device");
}
