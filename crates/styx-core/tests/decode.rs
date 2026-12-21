use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use styx_core::Player;

fn make_fixture(dir: &Path, name: &str, with_audio: bool) -> PathBuf {
    let out = dir.join(name);
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=size=320x240:rate=25"]);
    if with_audio {
        cmd.args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000"]);
    }
    cmd.args(["-t", "2", "-c:v", "mpeg4"]);
    if with_audio {
        cmd.args(["-c:a", "pcm_s16le"]);
    }
    cmd.arg(&out);
    let status = cmd.status().expect("ffmpeg CLI must be installed for tests");
    assert!(status.success());
    out
}

#[test]
fn opens_av_file_and_yields_frames_and_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_fixture(dir.path(), "av.mkv", true);
    let mut p = Player::open(&path).unwrap();
    assert!(p.has_audio());
    assert_eq!(p.video_size(), (320, 240));

    let f = p.next_video_frame().unwrap().expect("a video frame");
    assert_eq!((f.width, f.height), (320, 240));
    assert_eq!(f.rgba.len(), 320 * 240 * 4);

    let a = p.next_audio_chunk().unwrap().expect("an audio chunk");
    assert_eq!(a.rate, 48000);
    assert_eq!(a.channels, 1);
    assert!(!a.samples.is_empty());
}

#[test]
fn video_only_file_reports_no_audio() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_fixture(dir.path(), "v.mkv", false);
    let mut p = Player::open(&path).unwrap();
    assert!(!p.has_audio());
    assert!(p.next_audio_chunk().unwrap().is_none());
    assert!(p.next_video_frame().unwrap().is_some());
}

#[test]
fn frame_times_increase_and_seek_moves_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = make_fixture(dir.path(), "seek.mkv", true);
    let mut p = Player::open(&path).unwrap();
    let mut last = Duration::ZERO;
    for _ in 0..10 {
        let f = p.next_video_frame().unwrap().unwrap();
        assert!(f.pts >= last);
        last = f.pts;
    }
    p.seek(Duration::from_millis(0)).unwrap();
    let f = p.next_video_frame().unwrap().unwrap();
    assert!(f.pts < Duration::from_millis(200));
}

#[test]
fn missing_file_is_an_error_not_a_panic() {
    let err = Player::open(Path::new("/nonexistent/styx-test.mkv")).err().expect("error");
    assert!(err.to_string().contains("cannot open"));
}
