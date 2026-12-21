//! Audio output with a fallback chain: PipeWire, then PulseAudio, then the default
//! ALSA device, then each hardware card directly.

use alsa::pcm::{Access, Format, HwParams, PCM};
use alsa::{Direction, ValueOr};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no audio output could be opened; tried: {tried:?}")]
    NoDevice { tried: Vec<String> },
    #[error("alsa: {0}")]
    Alsa(#[from] alsa::Error),
}

/// Device names to try, in order, given the hardware card indices present.
pub fn candidates(hw_cards: &[u32]) -> Vec<String> {
    let mut v = vec!["pipewire".to_string(), "pulse".to_string(), "default".to_string()];
    v.extend(hw_cards.iter().map(|i| format!("hw:{i}")));
    v
}

pub struct Output {
    pcm: PCM,
    channels: u16,
    volume: f32,
    device: String,
}

impl Output {
    /// Open the first device in the fallback chain that accepts the stream format.
    pub fn open(rate: u32, channels: u16, hw_cards: &[u32]) -> Result<Self, Error> {
        let names = candidates(hw_cards);
        for name in &names {
            if let Ok(out) = Self::open_device(name, rate, channels) {
                return Ok(out);
            }
        }
        Err(Error::NoDevice { tried: names })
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
        Ok(Self { pcm, channels, volume: 1.0, device: name.to_string() })
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    /// Software volume, 0.0 (silent) to 1.0 (unity).
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, 1.0);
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
