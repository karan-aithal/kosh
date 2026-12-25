//! Details of music and videos, and a picture of a video, through the sandbox.
//! The files are made with `ffmpeg`, so the test needs it.
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};
use worker::{media, still::still, Media, Picture, Trouble};

fn worker() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_worker"))
}

/// One folder for all, made once.
fn demo() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("media-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Red for two seconds, then blue, with a whole picture every second.
        let make = r#"set -e
            two='color=red:s=320x180:d=2:r=25[a];color=blue:s=320x180:d=18:r=25[b];[a][b]concat'
            f() { ffmpeg -v error -nostdin -y -f lavfi -i "$two" -f lavfi -i sine=d=20 "$@"; }
            f -c:v libx264 -g 25 -c:a aac h264.mp4 &
            f -c:v libx264 -g 25 -c:a libmp3lame h264.mkv &
            f -c:v libvpx -g 25 -deadline realtime -c:a libopus vp8.webm &
            f -c:v mpeg4 -g 25 -c:a libmp3lame old.avi &
            f -c:v mpeg2video -g 25 old.mpg &
            s() { ffmpeg -v error -nostdin -y -f lavfi -i "sine=d=3:r=44100" "$@"; }
            s cd.wav
            wait
            ffmpeg -v error -nostdin -y -f lavfi -i color=green:s=90x60 -frames:v 1 cover.png
            for x in mp3 flac m4a; do
              ffmpeg -v error -nostdin -y -i cd.wav -i cover.png -map 0 -map 1 -c:v copy \
                -disposition:v attached_pic -ac 2 -metadata title="A <b>song</b>" \
                -metadata artist="Some Öne" -metadata album="Demo" -metadata date=1987 tags.$x
            done
            ffmpeg -v error -nostdin -y -i cd.wav -c:a libopus voice.opus
            ffmpeg -v error -nostdin -y -i h264.mp4 -t 1 -c copy -movflags frag_keyframe+empty_moov cut.mp4
            ffmpeg -v error -nostdin -y -f lavfi -i color=red:s=200x100:d=1 -vf setsar=1/2 wide.mkv
            head -c 3000 /dev/urandom >noise.mp4; cp noise.mp4 noise.mp3; : >nothing.mkv"#;
        let mut c = Command::new("bash");
        let made = c.args(["-c", make]).current_dir(&dir).status().unwrap();
        assert!(made.success());
        dir
    })
}

fn open(name: &str) -> File {
    File::open(demo().join(name)).unwrap()
}

fn about(name: &str) -> (Media, Option<Picture>) {
    media(worker(), open(name), 50, &|| false).unwrap_or_else(|e| panic!("{name}: {e:?}"))
}

fn seen(name: &str, at: u64) -> Result<Picture, Trouble> {
    still(worker(), &open(name), at, 100, &|| false)
}

fn near(a: Option<u64>, b: u64) -> bool {
    a.is_some_and(|a| a.abs_diff(b) < 100)
}

#[test]
fn videos() {
    for (name, video, sound) in [
        ("h264.mp4", "H.264", "AAC"),
        ("h264.mkv", "H.264", "MP3"),
        ("vp8.webm", "VP8", "Opus"),
        // Only its first lines are read.
        ("old.avi", "", ""),
    ] {
        let (m, cover) = about(name);
        assert!(near(m.length, 20_000), "{name}: {m:?}");
        assert_eq!(m.size, Some((320, 180)), "{name}");
        assert_eq!((&*m.video, &*m.sound), (video, sound), "{name}");
        assert!(cover.is_none());
    }
    for name in ["h264.mp4", "h264.mkv", "vp8.webm", "old.avi"] {
        let rate = about(name).0.rate;
        assert!(
            rate.is_some_and(|r| r.abs_diff(25_000) < 100),
            "{name}: {rate:?}"
        );
    }
    assert_eq!(about("h264.mp4").0.channels, Some(1));
    assert_eq!(about("cut.mp4").0.size, Some((320, 180)));
}

#[test]
fn a_picture_of_each() {
    for name in ["h264.mp4", "h264.mkv", "vp8.webm", "old.avi", "old.mpg"] {
        for (at, red) in [(0, true), (10_000, false)] {
            let p = seen(name, at).unwrap_or_else(|e| panic!("{name}: {e:?}"));
            assert!(matches!(p.size, (100, 56 | 57)), "{name}: {:?}", p.size);
            let is_red = p.points[0] > 200 && p.points[2] < 60;
            let is_blue = p.points[2] > 200 && p.points[0] < 60;
            assert!(if red { is_red } else { is_blue }, "{name} at {at}");
        }
    }
    // Later than its end: then the first.
    assert!(seen("cut.mp4", 500_000).is_ok());
    // Points that are half as wide as high.
    assert_eq!(seen("wide.mkv", 0).unwrap().size, (100, 100));
}

#[test]
fn music() {
    for (name, sound) in [
        ("tags.mp3", "MP3"),
        ("tags.flac", "FLAC"),
        ("tags.m4a", "AAC"),
    ] {
        let (m, cover) = about(name);
        assert!(near(m.length, 3000), "{name}: {m:?}");
        assert_eq!(
            (&*m.sound, m.channels, m.hertz),
            (sound, Some(2), Some(44_100))
        );
        let said = (&*m.title, &*m.artist, &*m.album, m.year);
        assert_eq!(
            said,
            ("A <b>song</b>", "Some Öne", "Demo", Some(1987)),
            "{name}"
        );
        let cover = cover.unwrap_or_else(|| panic!("{name}: no cover"));
        assert_eq!((cover.full, cover.size), ((90, 60), (50, 33)), "{name}");
    }
    for (name, sound) in [("cd.wav", "WAV"), ("voice.opus", "Opus")] {
        let (m, cover) = about(name);
        assert!(near(m.length, 3000) && cover.is_none(), "{name}: {m:?}");
        assert_eq!(m.sound, sound);
    }
}

#[test]
fn damaged_ones_end_well() {
    for name in ["noise.mp4", "noise.mp3", "nothing.mkv"] {
        let (m, cover) = about(name);
        assert!(m.size.is_none() && cover.is_none(), "{name}");
        assert!(seen(name, 0).is_err(), "{name}");
    }
    // Bytes changed here and there, and the end missing. Anything but a hang or nonsense.
    let bad = demo().join("bad");
    let mut n = 7u64;
    let mut next = |most: usize| {
        n = n
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (n >> 33) as usize % most
    };
    for name in [
        "h264.mp4",
        "h264.mkv",
        "old.avi",
        "tags.mp3",
        "tags.flac",
        "tags.m4a",
    ] {
        let good = fs::read(demo().join(name)).unwrap();
        for i in 0..12 {
            let mut b = good.clone();
            for _ in 0..20 {
                // The front is where the details are.
                let at = next(if i % 2 == 0 { 2000 } else { good.len() });
                b[at] = next(256) as u8;
            }
            if i % 3 == 0 {
                b.truncate(next(good.len()));
            }
            fs::write(&bad, &b).unwrap();
            let read = media(worker(), File::open(&bad).unwrap(), 50, &|| false);
            let fine = !matches!(read, Err(Trouble::NoSandbox(_) | Trouble::TooSlow));
            assert!(fine, "{name} {i}: {:?}", read.err());
            if i < 4 && !name.starts_with("tags") {
                let p = still(worker(), &File::open(&bad).unwrap(), 0, 50, &|| false);
                assert!(!matches!(p, Err(Trouble::NoSandbox(_))), "{name} {i}");
            }
        }
    }
}

#[test]
fn cancel_is_quick() {
    let file = open("h264.mp4");
    let start = std::time::Instant::now();
    let p = still(worker(), &file, 0, 100, &|| true);
    assert!(matches!(p, Err(Trouble::Stopped)));
    assert!(start.elapsed().as_secs() < 2);
}
