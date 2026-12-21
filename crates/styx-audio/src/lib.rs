pub mod doctor;
pub mod fix;
pub mod output;
pub mod quirks;

pub use doctor::{
    diagnose, firmware_problem, gather, parse_cards, parse_muted, Card, DoctorInputs, Finding,
    Level, MutedControl, Report,
};
pub use fix::{apply, is_debian_like, propose, Command, Fix, Outcome, Runner, SystemRunner, Verify};
pub use output::{candidates, hardware_card_indices, Error, Output};
pub use quirks::{quirks_for, Quirk, QUIRKS};
