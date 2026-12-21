pub mod output;
pub mod quirks;

pub use output::{candidates, Error, Output};
pub use quirks::{quirks_for, Quirk, QUIRKS};
