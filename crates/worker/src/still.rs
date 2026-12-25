//! One picture out of a video. That takes the system's `ffmpeg`, which knows every kind there is
//! and gets its corrections from the system. It runs in the same box as the worker, with the
//! system's libraries to read and nothing else, and under a lock that the worker puts on before
//! it turns into it. Without `ffmpeg` there is no picture.
use crate::{lock_program, Limits, Picture, Talk, Trouble};
use std::{fs::File, io::Write, os::unix::process::CommandExt, path::Path, process::Command};

const FFMPEG: &str = "/usr/bin/ffmpeg";
const INSIDE: &str = "/ffmpeg";
const FILE: &str = "/in";
/// Read-only, and the same on every computer with this system.
const LIBRARIES: [&str; 6] = [
    "/usr/lib",
    "/usr/lib64",
    "/lib",
    "/lib64",
    "/etc/ld.so.cache",
    // Only links: Debian and Ubuntu choose some libraries with them.
    "/etc/alternatives",
];
/// Large films in the newest kinds need more than a document.
const MEMORY: u64 = 3 << 30;
const SECONDS: u64 = 10;
const TIME: std::time::Duration = std::time::Duration::from_secs(SECONDS);

pub fn possible() -> bool {
    Path::new(FFMPEG).is_file()
}

/// The picture near `at`, in thousandths of a second, or the first one. No side is longer than
/// `side`. `file` has to be open for reading only. Blocks.
pub fn still(
    worker: &Path,
    file: &File,
    at: u64,
    side: u16,
    cancel: &dyn Fn() -> bool,
) -> Result<Picture, Trouble> {
    if !possible() {
        return Err(Trouble::Refused("needs ffmpeg".into()));
    }
    let there = LIBRARIES.iter().filter(|l| Path::new(l).exists());
    let mut files: Vec<(&Path, &str)> = there.map(|l| (Path::new(l), *l)).collect();
    files.push((Path::new(FFMPEG), INSIDE));
    // The input of bubblewrap, by the name it has for itself: `ffmpeg` wants to go back and forth
    // in it, which older ones only do in a file with a name.
    files.push((Path::new("/proc/self/fd/0"), FILE));
    let mut last = Trouble::Crashed;
    for at in [Some(at).filter(|at| *at > 0), Some(0)]
        .into_iter()
        .flatten()
    {
        let job = ["still".to_owned(), at.to_string(), side.to_string()];
        let again = file.try_clone().map_err(|_| Trouble::Crashed)?;
        let talk = Talk::start(worker, &files, &job, again, Some(TIME), cancel)?;
        let most = usize::from(side).pow(2) * 3 + 64;
        match talk.rest(most).and_then(|b| read(&b, side)) {
            Err(e @ (Trouble::Crashed | Trouble::Nonsense)) => last = e,
            r => return r,
        }
    }
    Err(last)
}

/// The plainest kind of picture there is: "P6", width, height and 255, each on a line or beside
/// the other, then three bytes for each point.
fn read(b: &[u8], side: u16) -> Result<Picture, Trouble> {
    if b.is_empty() {
        return Err(Trouble::Crashed);
    }
    let sane = || {
        let mut at = 0;
        let mut word = || {
            let len = b[at..].iter().take(8).position(u8::is_ascii_whitespace)?;
            let word = std::str::from_utf8(&b[at..at + len]).ok()?;
            at += len + 1;
            Some((word, at))
        };
        let kind = word()?.0;
        let mut number = || word()?.0.parse().ok();
        let (w, h): (u32, u32) = (number()?, number()?);
        let (depth, start) = word()?;
        let fits = |n: u32| (1..=u32::from(side)).contains(&n);
        let points = &b[start..];
        let good = kind == "P6" && depth == "255" && fits(w) && fits(h);
        (good && points.len() as u64 == u64::from(w) * u64::from(h) * 3).then_some((w, h, points))
    };
    let (w, h, points) = sane().ok_or(Trouble::Nonsense)?;
    let solid = |p: &[u8; 3]| [p[0], p[1], p[2], 255];
    Ok(Picture {
        full: (w, h),
        size: (w, h),
        more: 0,
        points: points.as_chunks().0.iter().flat_map(solid).collect(),
    })
}

/// In the box. Comes back only if that failed.
#[doc(hidden)]
pub fn become_ffmpeg(at: u64, side: u16) -> u8 {
    let limits = Limits {
        memory: MEMORY,
        seconds: SECONDS,
        kept: 0,
    };
    let mut out = std::io::stdout();
    let ready = lock_program(&limits).is_ok() && out.write_all(b"R").is_ok() && out.flush().is_ok();
    if !ready {
        return 3;
    }
    // Points that are not square are made so.
    let by = format!("min(1,{side}/max(iw*sar,ih))");
    let size = format!("scale=w='max(1,trunc(iw*sar*{by}))':h='max(1,trunc(ih*{by}))'");
    let _ = Command::new(INSIDE)
        .args(["-v", "quiet", "-nostdin", "-threads", "1"])
        // From the last whole picture before it: that is quick.
        .args(["-noaccurate_seek", "-ss"])
        .arg(format!("{}.{:03}", at / 1000, at % 1000))
        .args(["-i", FILE, "-map", "0:V:0", "-frames:v", "1", "-vf", &size])
        .args(["-c:v", "ppm", "-f", "image2pipe", "pipe:1"])
        .exec();
    4
}

#[test]
fn plain_pictures() {
    let p = read(b"P6\n2 1\n255\n\n \x01abc", 2).unwrap();
    assert_eq!(
        (p.size, &p.points[..]),
        ((2, 1), &b"\n \x01\xffabc\xff"[..])
    );
    for bad in [
        &b"P6"[..],
        b"P5\n1 1\n255\nabc",
        b"P6\n1 1\n255\nab",
        b"P6\n1 1\n255\nabcd",
        b"P6\n3 1\n255\nabcabcabc",
        b"P6\n0 1\n255\n",
        b"P6\n1 1\n65535\nabcabc",
        b"P6\n-1 1\n255\nabc",
        b"P6\n99999999999 1\n255\nabc",
    ] {
        assert_eq!(read(bad, 2).err(), Some(Trouble::Nonsense));
    }
}
