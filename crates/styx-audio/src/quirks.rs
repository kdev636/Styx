//! Per-machine ALSA workarounds. Entries are added only from real `styx doctor audio`
//! reports, never guessed, so the table starts empty.

/// A workaround for one sound card, matched on its ALSA card id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quirk {
    pub card_id: &'static str,
    /// Mixer controls to unmute and set to a usable level on open.
    pub unmute_controls: &'static [&'static str],
}

pub static QUIRKS: &[Quirk] = &[];

pub fn quirks_for(card_id: &str) -> Option<&'static Quirk> {
    QUIRKS.iter().find(|q| q.card_id == card_id)
}
