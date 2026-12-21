//! Window, presentation, and keyboard control. Frames are presented when the sync clock
//! says they are due; the window never decodes or writes audio itself.

use std::num::NonZeroU32;
use std::sync::atomic::Ordering;
use std::sync::mpsc::TryRecvError;
use std::sync::Arc;
use std::time::{Duration, Instant};

use softbuffer::{Context, Surface};
use styx_core::{SyncAction, VideoFrame};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, KeyEvent, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::playback::{Cmd, Handles, Info, Shared, VMsg};

const SEEK_STEP: Duration = Duration::from_secs(10);
const VOLUME_STEP: f32 = 0.05;
const MAX_WAIT: Duration = Duration::from_millis(10);

pub struct App {
    title: String,
    info: Info,
    shared: Arc<Shared>,
    handles: Handles,
    window: Option<Arc<Window>>,
    context: Option<Context<Arc<Window>>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    pending: Option<VideoFrame>,
    last_frame: Option<VideoFrame>,
    eof: bool,
    last_tick: Instant,
}

impl App {
    pub fn new(title: String, info: Info, shared: Arc<Shared>, handles: Handles) -> Self {
        Self {
            title,
            info,
            shared,
            handles,
            window: None,
            context: None,
            surface: None,
            pending: None,
            last_frame: None,
            eof: false,
            last_tick: Instant::now(),
        }
    }

    fn position(&self) -> Duration {
        self.shared.clock.lock().unwrap().position()
    }

    fn toggle_pause(&mut self) {
        let paused = !self.shared.paused.load(Ordering::Relaxed);
        self.shared.paused.store(paused, Ordering::Relaxed);
        let mut clock = self.shared.clock.lock().unwrap();
        if paused { clock.pause() } else { clock.resume() }
    }

    fn seek_relative(&mut self, forward: bool) {
        let now = self.position();
        let target = if forward { now + SEEK_STEP } else { now.saturating_sub(SEEK_STEP) };
        let gen = self.shared.gen.fetch_add(1, Ordering::Relaxed) + 1;
        self.shared.clock.lock().unwrap().jump(target);
        self.pending = None;
        self.eof = false;
        let _ = self.handles.cmd.send(Cmd::Seek { target, gen });
    }

    fn toggle_fullscreen(&self) {
        if let Some(w) = &self.window {
            let next = if w.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) };
            w.set_fullscreen(next);
        }
    }

    /// Advance playback: receive frames, present the due one, and say how long to sleep.
    fn pump(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let dt = now - self.last_tick;
        self.last_tick = now;
        if !self.shared.has_audio.load(Ordering::Relaxed) {
            self.shared.clock.lock().unwrap().advance(dt);
        }

        while self.pending.is_none() && !self.eof {
            match self.handles.video.try_recv() {
                Ok(VMsg::Frame { gen, frame }) => {
                    if gen == self.shared.gen.load(Ordering::Relaxed) {
                        self.pending = Some(frame);
                    }
                }
                Ok(VMsg::Eof) | Err(TryRecvError::Disconnected) => self.eof = true,
                Err(TryRecvError::Empty) => break,
            }
        }

        let mut wait = Duration::from_millis(4);
        if let Some(pts) = self.pending.as_ref().map(|f| f.pts) {
            let action = self.shared.clock.lock().unwrap().decide(pts);
            match action {
                SyncAction::Present => {
                    if let Some(f) = self.pending.take() {
                        self.draw(&f);
                        self.last_frame = Some(f);
                    }
                    wait = Duration::ZERO;
                }
                SyncAction::Drop => {
                    self.pending = None;
                    wait = Duration::ZERO;
                }
                SyncAction::Wait(d) => wait = d.min(MAX_WAIT),
            }
        } else if self.eof {
            // All frames are out; finish once the last one has played out.
            let end = self.last_frame.as_ref().map(|f| f.pts).unwrap_or_default();
            if self.position() >= end {
                event_loop.exit();
                return;
            }
        }

        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + wait));
    }

    /// Letterboxed nearest-neighbour blit of an RGBA frame into the window.
    fn draw(&mut self, f: &VideoFrame) {
        let (Some(window), Some(surface)) = (self.window.as_ref(), self.surface.as_mut()) else {
            return;
        };
        let size = window.inner_size();
        let (ww, wh) = (size.width.max(1), size.height.max(1));
        if surface.resize(NonZeroU32::new(ww).unwrap(), NonZeroU32::new(wh).unwrap()).is_err() {
            return;
        }
        let Ok(mut buf) = surface.buffer_mut() else { return };

        buf.fill(0);
        let (fw, fh) = (f.width.max(1), f.height.max(1));
        let scale = (ww as f64 / fw as f64).min(wh as f64 / fh as f64);
        let dw = ((fw as f64 * scale) as u32).clamp(1, ww);
        let dh = ((fh as f64 * scale) as u32).clamp(1, wh);
        let (ox, oy) = ((ww - dw) / 2, (wh - dh) / 2);
        for y in 0..dh {
            let sy = ((y as f64 / scale) as u32).min(fh - 1) as usize;
            let row = sy * fw as usize * 4;
            let out_row = ((oy + y) * ww + ox) as usize;
            for x in 0..dw {
                let sx = ((x as f64 / scale) as u32).min(fw - 1) as usize;
                let i = row + sx * 4;
                let px = (f.rgba[i] as u32) << 16 | (f.rgba[i + 1] as u32) << 8 | f.rgba[i + 2] as u32;
                buf[out_row + x as usize] = px;
            }
        }
        let _ = buf.present();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(self.title.clone())
            .with_inner_size(LogicalSize::new(self.info.width.max(320), self.info.height.max(240)));
        let window = match event_loop.create_window(attrs) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                eprintln!("styx: cannot create window: {e}");
                event_loop.exit();
                return;
            }
        };
        match Context::new(window.clone()).and_then(|c| {
            let s = Surface::new(&c, window.clone())?;
            Ok((c, s))
        }) {
            Ok((c, s)) => {
                self.context = Some(c);
                self.surface = Some(s);
            }
            Err(e) => {
                eprintln!("styx: cannot create drawing surface: {e}");
                event_loop.exit();
                return;
            }
        }
        self.window = Some(window);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(_) => {
                if let Some(f) = self.last_frame.take() {
                    self.draw(&f);
                    self.last_frame = Some(f);
                }
            }
            WindowEvent::KeyboardInput { event: KeyEvent { logical_key, state: ElementState::Pressed, .. }, .. } => {
                match logical_key {
                    Key::Named(NamedKey::Space) => self.toggle_pause(),
                    Key::Named(NamedKey::ArrowLeft) => self.seek_relative(false),
                    Key::Named(NamedKey::ArrowRight) => self.seek_relative(true),
                    Key::Named(NamedKey::ArrowUp) => self.shared.set_volume(self.shared.volume() + VOLUME_STEP),
                    Key::Named(NamedKey::ArrowDown) => self.shared.set_volume(self.shared.volume() - VOLUME_STEP),
                    Key::Named(NamedKey::Escape) => event_loop.exit(),
                    Key::Character(c) => match c.as_str() {
                        "q" => event_loop.exit(),
                        "m" => {
                            let m = !self.shared.muted.load(Ordering::Relaxed);
                            self.shared.muted.store(m, Ordering::Relaxed);
                        }
                        "f" => self.toggle_fullscreen(),
                        _ => {}
                    },
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.pump(event_loop);
    }
}
