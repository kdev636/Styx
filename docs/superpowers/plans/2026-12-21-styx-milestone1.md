# Styx Milestone 1 Implementation Plan

> **For agentic workers:** Executed natively in this session (user chose to build now). Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Play a local video file with correct A/V sync, ALSA audio fallback, keyboard controls, and `styx doctor audio`.

**Architecture:** A Cargo workspace of three crates. `styx-core` owns demux, decode, and the A/V sync clock with no device dependencies. `styx-audio` owns the ALSA output chain, the quirk table, and the doctor checks. `styx` is the binary: CLI, window (winit + softbuffer), and keyboard input.

**Tech Stack:** Rust stable, `ffmpeg-next` (FFmpeg 6.1 headers), `alsa` crate, `winit`, `softbuffer`.

**Spec:** `docs/superpowers/specs/2026-12-21-styx-player-design.md`

## Global Constraints

- FFmpeg 6.1 system libraries; no other media libraries.
- Everything except the window and real audio output must run headless in tests.
- No model names or tool names in commits or code comments.

## Review Focus

- Audio stream absent: playback runs video-only without panicking.
- Video stream absent (audio file): the file is rejected with a clear message.
- Unreadable or nonexistent path: a clear error and nonzero exit, not a panic.
- Pause then resume keeps A/V in sync (clock does not jump forward on resume).
- No sound card present: `doctor audio` reports "no card" and the next step, and exits nonzero.

---

### Task 1: Workspace scaffold

**Files:** Create `Cargo.toml` (workspace), `crates/styx-core/{Cargo.toml,src/lib.rs}`, `crates/styx-audio/{Cargo.toml,src/lib.rs}`, `crates/styx/{Cargo.toml,src/main.rs}`, `.gitignore`.

- [ ] Write a workspace whose members are the three crates; `styx` depends on the other two.
- [ ] Add `ffmpeg-next` (matching FFmpeg 6.1) to `styx-core`, `alsa` to `styx-audio`.
- [ ] Run `cargo build --workspace`. Expected: builds with no errors.
- [ ] Commit: `Scaffold Styx workspace`.

### Task 2: A/V sync clock (styx-core, TDD)

**Interfaces:** Produces `pub enum SyncAction { Present, Wait(Duration), Drop }` and `pub struct SyncClock` with `fn new() -> Self`, `fn set_audio_position(&mut self, Duration)`, `fn decide(&self, video_pts: Duration) -> SyncAction`, `fn pause(&mut self)`, `fn resume(&mut self)`.

- [ ] Write tests first: video 40ms ahead of audio returns `Wait(40ms)`; video at audio position returns `Present`; video 100ms behind returns `Drop`; pausing freezes the reported position and resume does not jump forward.
- [ ] Run `cargo test -p styx-core`. Expected: FAIL (types missing).
- [ ] Implement with the audio position as master; the paused state stores the position and resume continues from it.
- [ ] Run tests. Expected: PASS. Commit: `Add audio-master A/V sync clock`.

### Task 3: Demux and decode (styx-core)

**Interfaces:** Produces `pub struct Player` with `fn open(path: &Path) -> Result<Player, Error>`, `fn next_video_frame(&mut self) -> Result<Option<VideoFrame>, Error>` (RGBA8, width, height, pts), `fn next_audio_chunk(&mut self) -> Result<Option<AudioChunk>, Error>` (interleaved f32, rate, channels, pts), `fn seek(&mut self, Duration)`, `fn has_audio(&self) -> bool`.

- [ ] Test: generate a 2-second fixture (`testsrc` video + `sine` audio) with the `ffmpeg` CLI into a temp dir; assert `open` reports audio and video, that frames come out at the expected size, and that the video-only file yields `has_audio() == false`. Missing file returns `Error`, not a panic.
- [ ] Run to see FAIL, implement, run to see PASS.
- [ ] Commit: `Add FFmpeg demux and decode`.

### Task 4: ALSA output with fallback and quirks (styx-audio)

**Interfaces:** Produces `pub fn open_output(rate: u32, channels: u16) -> Result<Output, Error>` with `fn write(&mut self, &[f32])` and `fn set_volume(&mut self, f32)`. Produces `pub struct Quirk { card_id: &'static str, fix: MixerFix }` and `pub fn quirks_for(card_id: &str) -> Option<&'static Quirk>`.

- [ ] Test: the quirk lookup returns a match for a known card id and `None` otherwise; the fallback order is `pipewire`, `pulse`, `default`, then `hw:` cards, asserted as a pure function returning the candidate list.
- [ ] Test: writing a short buffer to the `null` ALSA device succeeds.
- [ ] Implement, run, PASS. Commit: `Add ALSA output with fallback chain`.

### Task 5: Doctor audio (styx-audio)

**Interfaces:** Produces `pub struct Report` and `pub fn diagnose(inputs: &DoctorInputs) -> Report`, where `DoctorInputs` holds the card list, the dmesg lines, and whether a sound server is running. `pub fn gather() -> DoctorInputs` reads them from ALSA, `/proc`, and `dmesg`.

- [ ] Test the pure `diagnose` with fixtures: no cards (suggest enabling HD Audio in BIOS), cards present but a firmware line in dmesg (suggest installing SOF firmware), cards present and a server running (healthy).
- [ ] Implement, run, PASS. Commit: `Add styx doctor audio diagnostics`.

### Task 6: Window, playback loop, and keyboard (styx)

**Interfaces:** Consumes Tasks 2–5. Produces the CLI: `styx play <file>` and `styx doctor audio`.

- [ ] Playback loop: an audio thread feeds `Output`, the audio position drives `SyncClock`, and the main thread presents frames by `SyncAction` into a softbuffer surface.
- [ ] Keys: space pauses or resumes, left/right seek 10s, up/down volume, `m` mute, `f` fullscreen, `q` quits.
- [ ] Verify: `cargo build --workspace` and `cargo test --workspace` pass. Run `styx doctor audio` here and record the output (this container has no sound hardware, so it should report no cards).
- [ ] Commit: `Add playback window and CLI`.

### Task 7: Verification

- [ ] Run `cargo test --workspace` and `cargo clippy --workspace`. Record the output.
- [ ] Run `styx play` on the generated fixture under Xvfb if available; otherwise state that the window path was not exercised.
