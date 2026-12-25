//! Reads ZIP, TAR and 7z archives. Runs only inside the sandbox. Archives inside archives stay
//! packed.
use sevenz_rust2 as seven;
use std::{
    io::{self, BufRead, BufReader, ErrorKind, Read, Seek, Write},
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};
use worker::{
    archive::{Out, Time, Wanted, MOST_NAME, MOST_PIECE},
    frame, reply, Answer, Input,
};

/// For what a packer has to remember, in KiB. The lock allows a little more in all.
const MOST_MEMORY: u32 = 800 << 10;
const UNKNOWN: &str = "is not an archive of a kind known here";
const LOCKED: &str = "is protected with a password";

/// Of one entry.
struct Head {
    name: Vec<u8>,
    is_dir: bool,
    size: u64,
    /// `u32::MAX`: not known.
    mode: u32,
    time: Time,
    /// It is known already that it can't be had.
    out: Option<Out>,
}

/// Gets one entry after the other. An error ends the reading.
trait Taker {
    /// Whether to unpack this one.
    fn wants(&mut self, h: &Head) -> io::Result<bool>;
    fn take(&mut self, h: &Head, data: Result<&mut dyn Read, Out>) -> io::Result<()>;
}

/// What the type of a file in `mode` says against it.
fn odd(mode: u32) -> Option<Out> {
    match mode & 0o170_000 {
        0 | 0o040_000 | 0o100_000 => None,
        0o120_000 => Some(Out::Link),
        _ => Some(Out::Special),
    }
}

/// Errors of the taker end it all. Everything else is a fault of the archive, put in words.
enum End {
    Taker(io::Error),
    Archive(String),
}
impl From<io::Error> for End {
    fn from(e: io::Error) -> End {
        End::Taker(e)
    }
}
fn bad(why: &str) -> End {
    End::Archive(why.into())
}
/// Texts of the libraries have English marks in them that would be shown as codes.
fn damaged(e: impl ToString) -> End {
    let why = e.to_string().replace(['\'', '"'], "");
    End::Archive(format!("is damaged: {why}"))
}

fn read(input: Input, taker: &mut dyn Taker) -> Result<(), End> {
    let mut input = BufReader::with_capacity(64 << 10, input);
    let mut start = vec![];
    input.by_ref().take(512).read_to_end(&mut start)?;
    input.rewind()?;
    let limit = MOST_MEMORY;
    match start.as_slice() {
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] => zip(input, taker),
        [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c, ..] => seven(input, taker),
        [0x1f, 0x8b, ..] => tar_in(flate2::bufread::MultiGzDecoder::new(input), taker),
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => tar_in(
            lzma_rust2::XzReader::new_mem_limit(input, true, limit),
            taker,
        ),
        [b'B', b'Z', b'h', ..] => tar_in(bzip2::bufread::MultiBzDecoder::new(input), taker),
        [0x28, 0xb5, 0x2f, 0xfd, ..] => tar_in(Zst::Between(input), taker),
        [] => Err(bad("is empty")),
        _ => tar(tar::Archive::new(input).entries_with_seek(), taker),
    }
}

/// ruzstd reads one frame. There can be several.
enum Zst<R: BufRead> {
    Between(R),
    In(Box<ruzstd::decoding::StreamingDecoder<R, ruzstd::decoding::FrameDecoder>>),
    Lost,
}
impl<R: BufRead> Read for Zst<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            *self = match std::mem::replace(self, Zst::Lost) {
                Zst::Lost => return Err(ErrorKind::InvalidData.into()),
                Zst::Between(mut r) => {
                    if r.fill_buf()?.is_empty() {
                        *self = Zst::Between(r);
                        return Ok(0);
                    }
                    let most = u64::from(MOST_MEMORY) << 10;
                    let new = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(r, most);
                    Zst::In(Box::new(new.map_err(io::Error::other)?))
                }
                Zst::In(mut d) => match d.read(buf)? {
                    0 if !buf.is_empty() => Zst::Between(d.into_inner()),
                    n => {
                        *self = Zst::In(d);
                        return Ok(n);
                    }
                },
            }
        }
    }
}

fn tar_in(packed: impl Read, taker: &mut dyn Taker) -> Result<(), End> {
    tar(tar::Archive::new(packed).entries(), taker)
}

fn tar<R: Read>(all: io::Result<tar::Entries<R>>, taker: &mut dyn Taker) -> Result<(), End> {
    let mut first = true;
    for entry in all.map_err(damaged)? {
        let mut entry = match entry {
            Ok(e) => e,
            // Then nothing says that it is an archive at all.
            Err(_) if first => return Err(bad(UNKNOWN)),
            Err(e) => return Err(damaged(e)),
        };
        first = false;
        let (header, name) = (entry.header(), entry.path_bytes().into_owned());
        let kind = header.entry_type();
        if kind.is_pax_global_extensions() {
            continue; // about the archive
        }
        let is_dir = kind.is_dir() || name.ends_with(b"/");
        let is_file = kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse();
        let time = header.mtime().ok().and_then(|t| i64::try_from(t).ok());
        let h = Head {
            is_dir,
            size: if is_file { entry.size() } else { 0 },
            mode: header.mode().unwrap_or(u32::MAX),
            time: time.map_or(Time::Unknown, Time::Unix),
            out: match () {
                () if is_dir || is_file => None,
                () if kind.is_symlink() || kind.is_hard_link() => Some(Out::Link),
                () => Some(Out::Special),
            },
            name,
        };
        if taker.wants(&h)? {
            taker.take(&h, Ok(&mut entry))?;
        }
    }
    Ok(())
}

fn zip<R: Read + Seek>(input: R, taker: &mut dyn Taker) -> Result<(), End> {
    use zip::result::ZipError as E;
    let mut zip = zip::ZipArchive::new(input).map_err(damaged)?;
    // The same bytes in many files: only made to fill a drive.
    if zip.has_overlapping_files().unwrap_or(false) {
        return Err(bad("is damaged: its files lie on top of each other"));
    }
    let twice = zip.has_duplicate_names();
    for i in 0..zip.len() {
        let e = zip.by_index_data(i).map_err(damaged)?;
        let raw = e.name_raw();
        // Many programs do not say that it is UTF-8.
        let name = match (str::from_utf8(raw), e.name()) {
            (Err(_), Ok(n)) => n.into_owned().into_bytes(),
            _ => raw.to_vec(),
        };
        let mode = e.unix_mode();
        let wall = e.last_modified().map(|t| {
            let (y, m, d) = (t.year().into(), t.month().into(), t.day().into());
            let time = [t.hour(), t.minute(), t.second()].map(i64::from);
            days(y, m, d) * 86400 + time[0] * 3600 + time[1] * 60 + time[2]
        });
        let h = Head {
            name,
            is_dir: e.is_dir(),
            size: e.size(),
            mode: mode.unwrap_or(u32::MAX),
            time: wall.map_or(Time::Unknown, Time::Wall),
            out: mode.and_then(odd).or(e.encrypted().then_some(Out::Locked)),
        };
        if taker.wants(&h)? {
            match zip.by_index(i) {
                Ok(mut data) => taker.take(&h, Ok(&mut data))?,
                Err(E::CompressionMethodNotSupported(_) | E::UnsupportedArchive(_)) => {
                    taker.take(&h, Err(Out::Method))?;
                }
                Err(_) => taker.take(&h, Err(Out::Damaged))?,
            }
        }
    }
    match twice {
        true => Err(bad(
            "has the same name more than once: only the last was read",
        )),
        false => Ok(()),
    }
}

/// From 1970-01-01. The usual way, with years that start in March.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let of_year = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    365 * y + y / 4 - y / 100 + y / 400 + of_year - 719_468
}

fn seven<R: Read + Seek>(mut input: R, taker: &mut dyn Taker) -> Result<(), End> {
    let (none, limit) = (seven::Password::empty(), MOST_MEMORY as usize);
    let archive = seven::Archive::read_with_memory_limit(&mut input, &none, limit);
    let archive = archive.map_err(|e| match e {
        seven::Error::PasswordRequired | seven::Error::MaybeBadPassword(_) => bad(LOCKED),
        seven::Error::UnsupportedCompressionMethod(m) if m.contains("AES") => bad(LOCKED),
        e => damaged(e),
    })?;
    let mut blocks: Vec<_> = archive.blocks.iter().map(|_| vec![]).collect();
    for (i, e) in archive.files.iter().enumerate() {
        // Unix programs keep the mode in the upper half.
        let bits = e.windows_attributes;
        let mode = (e.has_windows_attributes && bits & 0x8000 != 0).then_some(bits >> 16);
        // Tenths of microseconds since 1601.
        let ticks = seven_ticks(e.last_modified_date);
        let h = Head {
            name: e.name.clone().into_bytes(),
            is_dir: e.is_directory,
            size: e.size,
            mode: mode.unwrap_or(u32::MAX),
            time: match e.has_last_modified_date {
                true => Time::Unix(ticks),
                false => Time::Unknown,
            },
            out: if e.is_anti_item {
                Some(Out::Special)
            } else if e.has_windows_attributes && bits & 0x400 != 0 {
                Some(Out::Link)
            } else {
                mode.and_then(odd)
                    .or(archive.is_file_encrypted(i).then_some(Out::Locked))
            },
        };
        let wanted = taker.wants(&h)?;
        match archive.stream_map.file_block_index.get(i) {
            Some(Some(b)) if e.has_stream => blocks[*b].push((h, wanted)),
            _ if wanted => taker.take(&h, Ok(&mut io::empty()))?,
            _ => {}
        }
    }
    // Everything in a block is packed together, so one is read to its last wanted file.
    for (b, files) in blocks.iter().enumerate() {
        let Some(last) = files.iter().rposition(|f| f.1) else {
            continue;
        };
        let mut at = 0;
        let mut stopped = None;
        // One thread: the lock forbids others.
        let block =
            seven::BlockDecoder::new_with_memory_limit(1, limit, b, &archive, &none, &mut input);
        let r = block.for_each_entries(&mut |e, data| {
            if !e.has_stream {
                return Ok(true);
            }
            let Some((h, wanted)) = files.get(at) else {
                return Ok(false);
            };
            at += 1;
            if *wanted {
                if let Err(e) = taker.take(h, Ok(data)) {
                    stopped = Some(e);
                    return Ok(false);
                }
            }
            Ok(at <= last)
        });
        if let Some(e) = stopped {
            return Err(End::Taker(e));
        }
        let why = match r {
            Ok(_) => Out::Damaged,
            Err(seven::Error::UnsupportedCompressionMethod(_) | seven::Error::Unsupported(_)) => {
                Out::Method
            }
            Err(_) => Out::Damaged,
        };
        for (h, _) in files.iter().skip(at).filter(|f| f.1) {
            taker.take(h, Err(why))?;
        }
    }
    Ok(())
}

fn seven_ticks(t: seven::NtTime) -> i64 {
    (u64::from(t) / 10_000_000) as i64 - 11_644_473_600
}

struct List {
    all: Vec<u8>,
    most: usize,
    end: Instant,
    full: bool,
}
impl Taker for List {
    fn wants(&mut self, h: &Head) -> io::Result<bool> {
        let name = &h.name[..h.name.len().min(MOST_NAME)];
        self.full = self.all.len() + name.len() + 11 > self.most || Instant::now() >= self.end;
        if self.full {
            return Err(ErrorKind::Interrupted.into());
        }
        self.all.push(h.is_dir.into());
        self.all.extend(h.size.to_le_bytes());
        self.all.extend((name.len() as u16).to_le_bytes());
        self.all.extend(name);
        Ok(false)
    }
    fn take(&mut self, _: &Head, _: Result<&mut dyn Read, Out>) -> io::Result<()> {
        Ok(())
    }
}

pub fn list(input: Input, most: usize, seconds: u64) -> Answer {
    let mut l = List {
        all: vec![],
        most,
        end: Instant::now() + Duration::from_secs(seconds),
        full: false,
    };
    match read(input, &mut l) {
        // Shows what there is, also of one that is damaged further on.
        Err(End::Archive(why)) if l.all.is_empty() => Err(why),
        Err(End::Taker(e)) if !l.full => Err(format!("is damaged: {e}")),
        Err(_) => Ok((l.all, true)),
        Ok(()) => Ok((l.all, false)),
    }
}

struct Send<'a> {
    out: &'a mut dyn Write,
    wanted: Wanted,
    furthest: Arc<AtomicU64>,
    told: u64,
}
impl Send<'_> {
    fn leave(&mut self, h: &Head, why: Out) -> io::Result<()> {
        let name = &h.name[..h.name.len().min(MOST_NAME)];
        frame(self.out, b'S', &[&[why.code()], name])
    }
}
impl Taker for Send<'_> {
    fn wants(&mut self, h: &Head) -> io::Result<bool> {
        if !self.wanted.has(&h.name) {
            return Ok(false);
        }
        let long = (h.name.len() > MOST_NAME).then_some(Out::LongName);
        if let Some(why) = long.or(h.out) {
            return self.leave(h, why).map(|()| false);
        }
        if h.is_dir {
            frame(self.out, b'D', &[&h.mode.to_le_bytes(), &h.name])?;
        }
        Ok(!h.is_dir)
    }

    fn take(&mut self, h: &Head, data: Result<&mut dyn Read, Out>) -> io::Result<()> {
        let data = match data {
            Ok(d) => d,
            Err(why) => return self.leave(h, why),
        };
        let (kind, time) = match h.time {
            Time::Unknown => (0, 0),
            Time::Unix(t) => (1, t),
            Time::Wall(t) => (2, t),
        };
        let mode = h.mode.to_le_bytes();
        let parts: [&[u8]; 4] = [&mode, &[kind], &time.to_le_bytes(), &h.name];
        frame(self.out, b'F', &parts)?;
        let (mut buf, mut total) = (vec![0; MOST_PIECE], 0);
        loop {
            // A wrong checksum is an error at the end.
            let n = match data.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return self.leave(h, Out::Damaged),
            };
            total += n as u64;
            if n == 0 {
                break;
            }
            frame(self.out, b'B', &[&buf[..n]])?;
            let at = self.furthest.load(Relaxed);
            if at - self.told > 1 << 20 {
                self.told = at;
                frame(self.out, b'P', &[&at.to_le_bytes()])?;
            }
        }
        match total == h.size {
            true => frame(self.out, b'E', &[]),
            false => self.leave(h, Out::Damaged),
        }
    }
}

pub fn unpack(input: Input, wanted: Wanted, out: &mut dyn Write) -> io::Result<()> {
    let mut send = Send {
        out,
        wanted,
        furthest: input.furthest(),
        told: 0,
    };
    let r = read(input, &mut send);
    match r {
        Ok(()) => reply(out, Ok((vec![], false))),
        Err(End::Archive(why)) => reply(out, Err(why)),
        Err(End::Taker(e)) => Err(e),
    }
}

#[test]
fn days_since_1970() {
    assert_eq!(days(1970, 1, 1), 0);
    assert_eq!(days(2000, 3, 1), 11017);
    assert_eq!(days(2024, 2, 29), 19782);
}
