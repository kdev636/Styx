//! Demux and decode with FFmpeg. Produces RGBA video frames and interleaved
//! f32 audio chunks, each tagged with a presentation time.

use std::collections::VecDeque;
use std::path::Path;
use std::time::Duration;

use ffmpeg_next as ff;
use ff::format::{context::Input, sample::Type as SampleType, Pixel, Sample};
use ff::media::Type as MediaType;
use ff::software::{resampling, scaling};
use ff::util::frame::audio::Audio as AudioFrame;
use ff::util::frame::video::Video as VideoFrame_;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot open {path}: {source}")]
    Open { path: String, source: ff::Error },
    #[error("file has no video stream: {0}")]
    NoVideo(String),
    #[error("ffmpeg: {0}")]
    Ffmpeg(#[from] ff::Error),
}

#[derive(Debug, Clone)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pts: Duration,
    /// Tightly packed RGBA8, width * height * 4 bytes.
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct AudioChunk {
    pub rate: u32,
    pub channels: u16,
    pub pts: Duration,
    /// Interleaved f32 samples.
    pub samples: Vec<f32>,
}

pub struct Player {
    input: Input,
    video_index: usize,
    video_tb: f64,
    video_dec: ff::decoder::Video,
    video_scaler: Option<scaling::Context>,
    audio: Option<AudioPath>,
    video_q: VecDeque<VideoFrame>,
    audio_q: VecDeque<AudioChunk>,
    eof: bool,
}

struct AudioPath {
    index: usize,
    tb: f64,
    dec: ff::decoder::Audio,
    resampler: Option<resampling::Context>,
    rate: u32,
    channels: u16,
}

impl Player {
    pub fn open(path: &Path) -> Result<Self, Error> {
        ff::init()?;
        let shown = path.display().to_string();
        let input = ff::format::input(&path).map_err(|source| Error::Open {
            path: shown.clone(),
            source,
        })?;

        let vstream = input
            .streams()
            .best(MediaType::Video)
            .ok_or_else(|| Error::NoVideo(shown))?;
        let video_index = vstream.index();
        let video_tb = f64::from(vstream.time_base());
        let video_dec = ff::codec::context::Context::from_parameters(vstream.parameters())?
            .decoder()
            .video()?;

        let audio = match input.streams().best(MediaType::Audio) {
            Some(a) => {
                let dec = ff::codec::context::Context::from_parameters(a.parameters())?
                    .decoder()
                    .audio()?;
                Some(AudioPath {
                    index: a.index(),
                    tb: f64::from(a.time_base()),
                    dec,
                    resampler: None,
                    rate: 0,
                    channels: 0,
                })
            }
            None => None,
        };

        Ok(Self {
            input,
            video_index,
            video_tb,
            video_dec,
            video_scaler: None,
            audio,
            video_q: VecDeque::new(),
            audio_q: VecDeque::new(),
            eof: false,
        })
    }

    pub fn has_audio(&self) -> bool {
        self.audio.is_some()
    }

    pub fn video_size(&self) -> (u32, u32) {
        (self.video_dec.width(), self.video_dec.height())
    }

    pub fn next_video_frame(&mut self) -> Result<Option<VideoFrame>, Error> {
        while self.video_q.is_empty() && !self.eof {
            self.pump()?;
        }
        Ok(self.video_q.pop_front())
    }

    pub fn next_audio_chunk(&mut self) -> Result<Option<AudioChunk>, Error> {
        while self.audio_q.is_empty() && !self.eof && self.audio.is_some() {
            self.pump()?;
        }
        Ok(self.audio_q.pop_front())
    }

    /// Seek to `target` (keyframe at or before it), dropping buffered frames.
    pub fn seek(&mut self, target: Duration) -> Result<(), Error> {
        let ts = target.as_micros() as i64;
        self.input.seek(ts, ..ts)?;
        self.video_dec.flush();
        if let Some(a) = self.audio.as_mut() {
            a.dec.flush();
        }
        self.video_q.clear();
        self.audio_q.clear();
        self.eof = false;
        Ok(())
    }

    /// Read one packet (or signal EOF) and decode it into the queues.
    fn pump(&mut self) -> Result<(), Error> {
        let mut packets = self.input.packets();
        match packets.next() {
            Some((stream, packet)) => {
                drop(packets);
                if stream.index() == self.video_index {
                    self.video_dec.send_packet(&packet)?;
                    self.drain_video()?;
                } else if self.audio.as_ref().map(|a| a.index) == Some(stream.index()) {
                    let a = self.audio.as_mut().unwrap();
                    a.dec.send_packet(&packet)?;
                    drain_audio(a, &mut self.audio_q)?;
                }
            }
            None => {
                drop(packets);
                self.video_dec.send_eof()?;
                self.drain_video()?;
                if let Some(a) = self.audio.as_mut() {
                    a.dec.send_eof()?;
                    drain_audio(a, &mut self.audio_q)?;
                }
                self.eof = true;
            }
        }
        Ok(())
    }

    fn drain_video(&mut self) -> Result<(), Error> {
        let mut frame = VideoFrame_::empty();
        while self.video_dec.receive_frame(&mut frame).is_ok() {
            let (w, h) = (frame.width(), frame.height());
            let scaler = match self.video_scaler.as_mut() {
                Some(s) => s,
                None => {
                    let s = scaling::Context::get(
                        frame.format(),
                        w,
                        h,
                        Pixel::RGBA,
                        w,
                        h,
                        scaling::Flags::BILINEAR,
                    )?;
                    self.video_scaler.insert(s)
                }
            };
            let mut out = VideoFrame_::empty();
            scaler.run(&frame, &mut out)?;
            let stride = out.stride(0);
            let row = (w as usize) * 4;
            let src = out.data(0);
            let mut rgba = Vec::with_capacity(row * h as usize);
            for y in 0..h as usize {
                rgba.extend_from_slice(&src[y * stride..y * stride + row]);
            }
            let pts = secs(frame.pts().unwrap_or(0), self.video_tb);
            self.video_q.push_back(VideoFrame { width: w, height: h, pts, rgba });
        }
        Ok(())
    }
}

fn drain_audio(a: &mut AudioPath, q: &mut VecDeque<AudioChunk>) -> Result<(), Error> {
    let mut frame = AudioFrame::empty();
    while a.dec.receive_frame(&mut frame).is_ok() {
        let rate = a.dec.rate();
        let channels = frame.channels() as u16;
        // Some containers leave the layout unset; fill it in so the resampler sees
        // the same layout it was built with.
        let layout = match frame.channel_layout() {
            l if l.bits() != 0 => l,
            _ => ff::util::channel_layout::ChannelLayout::default(channels as i32),
        };
        frame.set_channel_layout(layout);
        let resampler = match a.resampler.as_mut() {
            Some(r) if a.rate == rate && a.channels == channels => r,
            _ => {
                a.rate = rate;
                a.channels = channels;
                let r = resampling::Context::get(
                    frame.format(),
                    layout,
                    rate,
                    Sample::F32(SampleType::Packed),
                    layout,
                    rate,
                )?;
                a.resampler.insert(r)
            }
        };
        let mut out = AudioFrame::empty();
        resampler.run(&frame, &mut out)?;
        let n = out.samples() * channels as usize;
        let samples: Vec<f32> = out.plane::<f32>(0)[..n].to_vec();
        let pts = secs(frame.pts().unwrap_or(0), a.tb);
        q.push_back(AudioChunk { rate, channels, pts, samples });
    }
    Ok(())
}

fn secs(pts: i64, tb: f64) -> Duration {
    Duration::from_secs_f64((pts as f64 * tb).max(0.0))
}
