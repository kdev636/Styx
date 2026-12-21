# Styx: Linux video player (design)

Date: 2026-12-21
Status: approved by the user ("build it"), with the calls marked **(my call)** below.

## Intent and why

Styx is a native Linux video player written in Rust. It aims to match mpv's playback
correctness and format coverage, and to beat it on GUI and on a few features mpv lacks.
It also has a specific job: get audio working for users whose Linux distribution leaves
their sound hardware broken, so installing Styx gets their sound back.

## Goals

- Play local files (MP4/MKV/WebM and everything FFmpeg decodes) with hardware decode
  where available (VA-API).
- Correct audio/video sync, with audio as the master clock.
- Keyboard-driven controls: play/pause, seek, volume, mute, fullscreen, quit.
- An audio output path that works when the default route is broken: direct ALSA first,
  and a diagnostics command (`styx doctor audio`) that reports why audio is dead.

## Non-goals (milestone 1)

- Subtitles, playlists, streaming/URLs, network protocols beyond local files.
- A Qt UI. The shell is GTK 4 (chosen by the user; see Approaches).
- Shipping kernel drivers or DKMS modules. A userspace player cannot add a driver the
  kernel lacks; that is a separate project.

## Anti-goals

- Playback that drifts out of sync or stutters on files mpv plays cleanly.
- A build that needs a running desktop session just to compile or test.

## Constraints

- Rust stable (1.97 here). FFmpeg 6.1 and ALSA headers installed as system packages.
- Development container has no display and no sound hardware. Tests must run headless:
  demux/decode/sync logic is unit-tested, audio output is checked against an ALSA null or
  file device, and the window is only smoke-tested under a virtual display.

## Approaches considered

1. **Own pipeline on FFmpeg, custom renderer (chosen).** FFmpeg for demux and decode,
   ALSA for audio, and our own clock and renderer. Most work, but the only route where we
   can actually beat mpv on sync, audio recovery, and features.
2. **libmpv core plus a custom GUI.** Fast to a working player, but our ceiling is mpv's,
   and "beats mpv" reduces to the interface. Rejected.
3. **GStreamer with GTK4.** Good Linux integration, but less control over frame timing and
   a heavier dependency. Rejected for now.

Shell and renderer within approach 1: the user asked for GTK 4, so the window is a
`gtk4` (0.9, GTK 4.14) application. Decoded RGBA frames are handed to a `GtkPicture` as
`gdk::MemoryTexture`s, and GTK handles letterboxing and fullscreen. An earlier milestone
used winit + softbuffer; it was replaced when the user asked for GTK 4. A wgpu renderer
remains a later option. **(user's request, then my call on the texture path)**

## Audio support (the recovery feature)

The player cannot make hardware work that the kernel does not support. It can work
around problems above the driver:

- **Output fallback chain:** PipeWire, then PulseAudio, then raw ALSA direct (`hw:`) on
  the chosen card. Each step is tried until one opens and plays.
- **Per-machine quirks:** a small shipped table of ALSA card/codec workarounds and mixer
  defaults (unmute, route to the speaker or headphone). **(my call)**
- **`styx doctor audio`:** reports the detected cards, the kernel driver in use, the
  firmware status (SOF messages in dmesg), whether the sound server is running, the
  BIOS-disabled symptom (no card present), and a concrete next step for each.

"Old radios" is not yet confirmed as Intel HDA sound chips or FM/DAB tuners. This design
**assumes Intel HDA sound chips**. The user's machine (12th Gen i5-12400, no sound) is
the first target. **(my call; to confirm)**

## Parts

- `styx-core`: demux, decode, A/V clock, sync logic (no UI or audio device dependency).
- `styx-audio`: output chain (PipeWire/Pulse/ALSA) and the quirk table.
- `styx-video`: frame presentation behind a trait (softbuffer now, wgpu later).
- `styx`: the binary: CLI, GTK 4 window, keyboard, and the `doctor` subcommand.

## What the builder leaves open

- Exact FFmpeg crate version (must match FFmpeg 6.1).
- Quirk table contents, which are filled in from real diagnostics, not guessed.
