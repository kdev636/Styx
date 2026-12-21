pub mod sync;

pub use sync::{SyncAction, SyncClock};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
