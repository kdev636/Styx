pub mod doctor;
pub mod output;
pub mod quirks;

pub use doctor::{diagnose, gather, parse_cards, Card, DoctorInputs, Finding, Level, Report};
pub use output::{candidates, hardware_card_indices, Error, Output};
pub use quirks::{quirks_for, Quirk, QUIRKS};
