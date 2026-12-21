pub mod decode;
pub mod sync;

pub use decode::{AudioChunk, Player, VideoFrame};
pub use sync::{SyncAction, SyncClock};

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
