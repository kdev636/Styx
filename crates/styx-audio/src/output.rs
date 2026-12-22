//! Audio output with a fallback chain: PipeWire, then PulseAudio, then the default
//! ALSA device, then each hardware card directly.

use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Direction, ValueOr};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no audio output could be opened:\n{}", .tried.iter().map(|(d, e)| format!("  {d}: {e}")).collect::<Vec<_>>().join("\n"))]
    NoDevice { tried: Vec<(String, String)> },
    #[error("alsa: {0}")]
    Alsa(#[from] alsa::Error),
}

/// Device names to try, in order, given the hardware card indices present.
/// `plughw:` comes before `hw:`: the plug layer converts format, rate and channel count
/// to what the card accepts, which raw `hw:` does not do.
pub fn candidates(hw_cards: &[u32]) -> Vec<String> {
    let mut v = vec!["pipewire".to_string(), "pulse".to_string(), "default".to_string()];
    v.extend(hw_cards.iter().map(|i| format!("plughw:{i}")));
    v.extend(hw_cards.iter().map(|i| format!("hw:{i}")));
    v
}

pub struct Output {
    pcm: PCM,
    channels: u16,
    rate: u32,
    volume: f32,
    device: String,
}

impl Output {
    /// Open the first device in the fallback chain that accepts the stream format.
    pub fn open(rate: u32, channels: u16, hw_cards: &[u32]) -> Result<Self, Error> {
        // STYX_AUDIO_DEVICE forces one device, for debugging a machine's audio setup.
        let names = match std::env::var("STYX_AUDIO_DEVICE") {
            Ok(dev) if !dev.is_empty() => vec![dev],
            _ => candidates(hw_cards),
        };
        let mut tried = Vec::new();
        for name in names {
            match Self::open_device(&name, rate, channels) {
                Ok(out) => return Ok(out),
                Err(e) => tried.push((name, e.to_string())),
            }
        }
        Err(Error::NoDevice { tried })
    }

    pub fn open_device(name: &str, rate: u32, channels: u16) -> Result<Self, Error> {
        let pcm = PCM::new(name, Direction::Playback, false)?;
        {
            let hwp = HwParams::any(&pcm)?;
            hwp.set_channels(channels as u32)?;
            hwp.set_rate(rate, ValueOr::Nearest)?;
            hwp.set_format(Format::float())?;
            hwp.set_access(Access::RWInterleaved)?;
            pcm.hw_params(&hwp)?;
        }
        pcm.prepare()?;
        Ok(Self { pcm, channels, rate, volume: 1.0, device: name.to_string() })
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    /// Software volume, 0.0 (silent) to 1.0 (unity).
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
    }

    /// Audio queued in the device but not yet heard. Subtract from the stream position
    /// so video sync follows what the listener hears.
    pub fn latency(&self) -> std::time::Duration {
        let frames = self.pcm.delay().unwrap_or(0).max(0) as u64;
        let rate = self.rate.max(1) as u64;
        std::time::Duration::from_nanos(frames * 1_000_000_000 / rate)
    }

    /// Write interleaved f32 samples. Recovers from underruns and blocks until accepted.
    pub fn write(&mut self, samples: &[f32]) -> Result<(), Error> {
        let scaled: Vec<f32> = samples.iter().map(|s| s * self.volume).collect();
        let frames = scaled.len() / self.channels as usize;
        let io = self.pcm.io_f32()?;
        let mut done = 0;
        while done < frames {
            let start = done * self.channels as usize;
            match io.writei(&scaled[start..]) {
                Ok(n) => done += n,
                Err(e) => self.pcm.try_recover(e, true)?,
            }
        }
        Ok(())
    }
}

/// Indices of hardware cards currently visible to ALSA (from `/proc/asound/cards`).
pub fn hardware_card_indices() -> Vec<u32> {
    std::fs::read_to_string("/proc/asound/cards")
        .map(|t| crate::doctor::parse_cards(&t).into_iter().map(|c| c.index).collect())
        .unwrap_or_default()
}
