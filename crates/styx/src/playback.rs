//! Threads that move media from the decoder to the audio device and the screen.
//!
//! The decode thread owns the FFmpeg `Player`; it never leaves that thread. Frames and
//! audio carry the seek generation they were decoded under, and receivers drop anything
//! from an older generation, so a seek never plays stale media.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use styx_audio::Output;
use styx_core::{AudioChunk, Player, SyncClock, VideoFrame};

const VIDEO_QUEUE: usize = 4;
const AUDIO_QUEUE: usize = 32;

#[derive(Debug, Clone, Copy)]
pub struct Info {
    pub width: u32,
    pub height: u32,
    pub has_audio: bool,
}

pub enum Cmd {
    Seek { target: Duration, gen: u64 },
}

pub enum VMsg {
    Frame { gen: u64, frame: VideoFrame },
    Eof,
}

pub enum AMsg {
    Chunk { gen: u64, chunk: AudioChunk },
    Eof,
}

/// State shared by the window, decode and audio threads.
pub struct Shared {
    pub clock: Mutex<SyncClock>,
    pub gen: AtomicU64,
    pub paused: AtomicBool,
    pub muted: AtomicBool,
    /// False when there is no audio master: either no audio stream, or the output failed.
    pub has_audio: AtomicBool,
    volume_bits: AtomicU32,
}

impl Shared {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            clock: Mutex::new(SyncClock::new()),
            gen: AtomicU64::new(0),
            paused: AtomicBool::new(false),
            muted: AtomicBool::new(false),
            has_audio: AtomicBool::new(false),
            volume_bits: AtomicU32::new(1.0f32.to_bits()),
        })
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.volume_bits.load(Ordering::Relaxed))
    }

    pub fn set_volume(&self, v: f32) {
        self.volume_bits.store(v.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    /// Gain applied to audio: zero when muted.
    pub fn effective_volume(&self) -> f32 {
        if self.muted.load(Ordering::Relaxed) { 0.0 } else { self.volume() }
    }
}

pub struct Handles {
    pub video: Receiver<VMsg>,
    pub cmd: SyncSender<Cmd>,
}

/// Open the file and start the decode and audio threads. Returns once the file is known
/// to be playable, or the open error.
pub fn start(path: PathBuf, shared: Arc<Shared>) -> Result<(Info, Handles), String> {
    let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<Info, String>>(1);
    let (vtx, vrx) = mpsc::sync_channel::<VMsg>(VIDEO_QUEUE);
    let (atx, arx) = mpsc::sync_channel::<AMsg>(AUDIO_QUEUE);
    let (cmd_tx, cmd_rx) = mpsc::sync_channel::<Cmd>(16);

    let decode_shared = shared.clone();
    thread::Builder::new()
        .name("styx-decode".into())
        .spawn(move || decode_thread(path, ready_tx, vtx, atx, cmd_rx, decode_shared))
        .map_err(|e| e.to_string())?;

    let info = ready_rx.recv().map_err(|e| e.to_string())??;
    shared.has_audio.store(info.has_audio, Ordering::Relaxed);
    if info.has_audio {
        thread::Builder::new()
            .name("styx-audio".into())
            .spawn(move || audio_thread(arx, shared))
            .map_err(|e| e.to_string())?;
    }
    Ok((info, Handles { video: vrx, cmd: cmd_tx }))
}

fn decode_thread(
    path: PathBuf,
    ready: SyncSender<Result<Info, String>>,
    vtx: SyncSender<VMsg>,
    atx: SyncSender<AMsg>,
    cmd_rx: Receiver<Cmd>,
    _shared: Arc<Shared>,
) {
    let mut player = match Player::open(&path) {
        Ok(p) => p,
        Err(e) => {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
    };
    let (width, height) = player.video_size();
    let has_audio = player.has_audio();
    if ready.send(Ok(Info { width, height, has_audio })).is_err() {
        return;
    }

    let mut gen = 0u64;
    let mut pending_v: Option<VMsg> = None;
    let mut pending_a: Option<AMsg> = None;
    let mut v_done = false;
    let mut a_done = !has_audio;

    loop {
        loop {
            match cmd_rx.try_recv() {
                Ok(Cmd::Seek { target, gen: g }) => {
                    if let Err(e) = player.seek(target) {
                        eprintln!("styx: seek failed: {e}");
                    }
                    gen = g;
                    pending_v = None;
                    pending_a = None;
                    v_done = false;
                    a_done = !has_audio;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }

        if pending_v.is_none() && !v_done {
            match player.next_video_frame() {
                Ok(Some(frame)) => pending_v = Some(VMsg::Frame { gen, frame }),
                Ok(None) => {
                    pending_v = Some(VMsg::Eof);
                    v_done = true;
                }
                Err(e) => {
                    eprintln!("styx: video decode stopped: {e}");
                    pending_v = Some(VMsg::Eof);
                    v_done = true;
                }
            }
        }
        if pending_a.is_none() && !a_done {
            match player.next_audio_chunk() {
                Ok(Some(chunk)) => pending_a = Some(AMsg::Chunk { gen, chunk }),
                Ok(None) => {
                    pending_a = Some(AMsg::Eof);
                    a_done = true;
                }
                Err(e) => {
                    eprintln!("styx: audio decode stopped: {e}");
                    pending_a = Some(AMsg::Eof);
                    a_done = true;
                }
            }
        }

        // Send each stream independently so one full queue never blocks the other.
        let mut progressed = false;
        if let Some(m) = pending_v.take() {
            match vtx.try_send(m) {
                Ok(()) => progressed = true,
                Err(TrySendError::Full(m)) => pending_v = Some(m),
                Err(TrySendError::Disconnected(_)) => return,
            }
        }
        if let Some(m) = pending_a.take() {
            match atx.try_send(m) {
                Ok(()) => progressed = true,
                Err(TrySendError::Full(m)) => pending_a = Some(m),
                // Audio thread gone (output failed): keep decoding video only.
                Err(TrySendError::Disconnected(_)) => a_done = true,
            }
        }
        if !progressed {
            thread::sleep(Duration::from_millis(2));
        }
    }
}

fn audio_thread(rx: Receiver<AMsg>, shared: Arc<Shared>) {
    let cards = styx_audio::hardware_card_indices();
    let mut out: Option<Output> = None;
    let mut open_fmt = (0u32, 0u16);

    while let Ok(msg) = rx.recv() {
        let (gen, chunk) = match msg {
            AMsg::Chunk { gen, chunk } => (gen, chunk),
            AMsg::Eof => break,
        };
        if gen != shared.gen.load(Ordering::Relaxed) {
            continue;
        }
        while shared.paused.load(Ordering::Relaxed)
            && gen == shared.gen.load(Ordering::Relaxed)
        {
            thread::sleep(Duration::from_millis(5));
        }
        if gen != shared.gen.load(Ordering::Relaxed) {
            continue;
        }

        let fmt = (chunk.rate, chunk.channels);
        if out.is_none() || open_fmt != fmt {
            match Output::open(chunk.rate, chunk.channels, &cards) {
                Ok(o) => {
                    eprintln!("styx: audio output: {}", o.device());
                    out = Some(o);
                    open_fmt = fmt;
                }
                Err(e) => {
                    // No usable output: fall back to a wall-clock master for video.
                    eprintln!("styx: no audio output, playing video without sound: {e}");
                    shared.has_audio.store(false, Ordering::Relaxed);
                    return;
                }
            }
        }
        let o = out.as_mut().expect("opened above");
        o.set_volume(shared.effective_volume());
        let frames = chunk.samples.len() / chunk.channels.max(1) as usize;
        let dur = Duration::from_secs_f64(frames as f64 / chunk.rate.max(1) as f64);
        if let Err(e) = o.write(&chunk.samples) {
            eprintln!("styx: audio write failed, playing video without sound: {e}");
            shared.has_audio.store(false, Ordering::Relaxed);
            return;
        }
        // Report the position the listener hears: written end minus device queue.
        let heard = (chunk.pts + dur).saturating_sub(o.latency());
        shared.clock.lock().unwrap().set_audio_position(heard);
    }
}
