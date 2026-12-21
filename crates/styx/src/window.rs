//! GTK 4 window. GTK does the drawing, letterboxing and fullscreen. Frames are handed to
//! a `GtkPicture` as memory textures. The main thread only presents frames the sync clock
//! says are due; decoding and audio live on their own threads.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::TryRecvError;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, glib};
use styx_core::{SyncAction, VideoFrame};

use crate::playback::{Cmd, Handles, Info, Shared, VMsg};

const SEEK_STEP: Duration = Duration::from_secs(10);
const VOLUME_STEP: f32 = 0.05;
const TICK: Duration = Duration::from_millis(4);

struct Core {
    shared: Arc<Shared>,
    handles: Handles,
    window: gtk::ApplicationWindow,
    picture: gtk::Picture,
    pending: Option<VideoFrame>,
    last_pts: Duration,
    eof: bool,
    last_tick: Instant,
}

/// Build the player window for `app` and start the presentation loop.
pub fn present(app: &gtk::Application, title: &str, info: Info, shared: Arc<Shared>, handles: Handles) {
    install_css();

    let picture = gtk::Picture::new();
    picture.set_content_fit(gtk::ContentFit::Contain);
    picture.set_hexpand(true);
    picture.set_vexpand(true);

    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(title)
        .default_width(info.width.max(320) as i32)
        .default_height(info.height.max(240) as i32)
        .child(&picture)
        .build();

    let core = Rc::new(RefCell::new(Core {
        shared,
        handles,
        window: window.clone(),
        picture,
        pending: None,
        last_pts: Duration::ZERO,
        eof: false,
        last_tick: Instant::now(),
    }));

    let keys = gtk::EventControllerKey::new();
    {
        let core = core.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            handle_key(&core, key);
            glib::Propagation::Stop
        });
    }
    window.add_controller(keys);

    {
        let core = core.clone();
        glib::timeout_add_local(TICK, move || pump(&core));
    }

    window.present();
}

fn install_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string("window { background-color: #000000; }");
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn position(core: &Core) -> Duration {
    core.shared.clock.lock().unwrap().position()
}

fn toggle_pause(core: &mut Core) {
    let paused = !core.shared.paused.load(Ordering::Relaxed);
    core.shared.paused.store(paused, Ordering::Relaxed);
    let mut clock = core.shared.clock.lock().unwrap();
    if paused { clock.pause() } else { clock.resume() }
}

fn seek_relative(core: &mut Core, forward: bool) {
    let now = position(core);
    let target = if forward { now + SEEK_STEP } else { now.saturating_sub(SEEK_STEP) };
    let gen = core.shared.gen.fetch_add(1, Ordering::Relaxed) + 1;
    core.shared.clock.lock().unwrap().jump(target);
    core.pending = None;
    core.eof = false;
    let _ = core.handles.cmd.send(Cmd::Seek { target, gen });
}

fn handle_key(core: &Rc<RefCell<Core>>, key: gdk::Key) {
    let mut c = core.borrow_mut();
    if key == gdk::Key::space {
        toggle_pause(&mut c);
    } else if key == gdk::Key::Left {
        seek_relative(&mut c, false);
    } else if key == gdk::Key::Right {
        seek_relative(&mut c, true);
    } else if key == gdk::Key::Up {
        let v = c.shared.volume() + VOLUME_STEP;
        c.shared.set_volume(v);
    } else if key == gdk::Key::Down {
        let v = c.shared.volume() - VOLUME_STEP;
        c.shared.set_volume(v);
    } else if key == gdk::Key::m || key == gdk::Key::M {
        let m = !c.shared.muted.load(Ordering::Relaxed);
        c.shared.muted.store(m, Ordering::Relaxed);
    } else if key == gdk::Key::f || key == gdk::Key::F {
        let fs = !c.window.is_fullscreen();
        c.window.set_fullscreened(fs);
    } else if key == gdk::Key::q || key == gdk::Key::Q || key == gdk::Key::Escape {
        c.window.close();
    }
}

/// One presentation tick. Returns `Break` once the file has fully played out.
fn pump(core: &Rc<RefCell<Core>>) -> glib::ControlFlow {
    let mut c = core.borrow_mut();
    let now = Instant::now();
    let dt = now - c.last_tick;
    c.last_tick = now;
    if !c.shared.has_audio.load(Ordering::Relaxed) {
        c.shared.clock.lock().unwrap().advance(dt);
    }

    while c.pending.is_none() && !c.eof {
        match c.handles.video.try_recv() {
            Ok(VMsg::Frame { gen, frame }) => {
                if gen == c.shared.gen.load(Ordering::Relaxed) {
                    c.pending = Some(frame);
                }
            }
            Ok(VMsg::Eof) | Err(TryRecvError::Disconnected) => c.eof = true,
            Err(TryRecvError::Empty) => break,
        }
    }

    if let Some(pts) = c.pending.as_ref().map(|f| f.pts) {
        let action = c.shared.clock.lock().unwrap().decide(pts);
        match action {
            SyncAction::Present => {
                if let Some(f) = c.pending.take() {
                    c.last_pts = f.pts;
                    show(&c.picture, f);
                }
            }
            SyncAction::Drop => c.pending = None,
            SyncAction::Wait(_) => {}
        }
    } else if c.eof && position(&c) >= c.last_pts {
        // Every frame is out and the last one has had its time on screen.
        c.window.close();
        return glib::ControlFlow::Break;
    }
    glib::ControlFlow::Continue
}

fn show(picture: &gtk::Picture, f: VideoFrame) {
    let stride = f.width as usize * 4;
    let (w, h) = (f.width as i32, f.height as i32);
    let bytes = glib::Bytes::from_owned(f.rgba);
    let texture = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &bytes, stride);
    picture.set_paintable(Some(&texture));
}
