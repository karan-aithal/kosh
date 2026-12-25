//! What music and videos say about themselves, and the picture of an album. Runs only inside the
//! sandbox. Nothing is played or decoded but that one picture.
use crate::pictures;
use lofty::{
    config::ParseOptions,
    file::{AudioFile, FileType, TaggedFileExt},
    picture::PictureType,
    probe::Probe,
    tag::{Accessor, ItemKey, Tag},
};
use std::{
    fmt::{Display, Write as _},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
};
use symphonia::core::{
    codecs::{
        audio::{well_known::*, AudioCodecId},
        video::{well_known::*, VideoCodecId},
        CodecParameters,
    },
    formats::{probe::Hint, FormatOptions, FormatReader, Track},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    units::{Duration, TimeBase},
};
use worker::{frame, reply, Input};

/// Letters of a tag. More are no name.
const MOST_NAME: usize = 400;

/// Two answers: lines, each with a word and what it is, and the picture.
pub fn media(file: Input, side: u16, out: &mut dyn Write) -> io::Result<()> {
    let mut lines = Lines(String::new());
    let mut cover = None;
    // One of them may give up in a bad way. The other can still know something.
    let film = std::panic::AssertUnwindSafe(|| {
        let mut l = Lines(String::new());
        (avi(file.clone(), &mut l) || film(file.clone(), &mut l)).then_some(l)
    });
    match std::panic::catch_unwind(film) {
        Ok(Some(l)) => lines = l,
        _ => cover = music(file, &mut lines),
    }
    frame(out, 0, &[lines.0.as_bytes()])?;
    let none = || Err("has no picture".to_owned());
    reply(
        out,
        cover.map_or_else(none, |c| pictures::picture(c, side, None)),
    )
}

struct Lines(String);

impl Lines {
    fn add(&mut self, what: &str, is: Option<impl Display>) {
        let Some(is) = is else { return };
        let is: String = is.to_string().chars().take(MOST_NAME).collect();
        let is = is.replace(|c: char| c.is_control(), " ");
        if !is.trim().is_empty() {
            let _ = writeln!(self.0, "{what} {}", is.trim());
        }
    }
}

struct Source(Input);
impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}
impl Seek for Source {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.0.seek(to)
    }
}
impl MediaSource for Source {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.0.size())
    }
}

/// MP4, MOV, Matroska and WebM. No, if there is nothing to see in it.
fn film(file: Input, l: &mut Lines) -> bool {
    let from = MediaSourceStream::new(Box::new(Source(file)), Default::default());
    let how = (FormatOptions::default(), MetadataOptions::default());
    let probe = symphonia::default::get_probe();
    let Ok(mut read) = probe.probe(&Hint::new(), from, how.0, how.1) else {
        return false;
    };
    let video = |t: &Track| match &t.codec_params {
        Some(CodecParameters::Video(v)) => Some((v.clone(), t.clone())),
        _ => None,
    };
    let Some((v, track)) = read.tracks().iter().find_map(video) else {
        return false;
    };
    let seconds = |base: Option<TimeBase>, d: Option<Duration>| {
        let s = base?.calc_duration(d?)?.as_secs_f64();
        Some(s).filter(|s| *s > 0.0)
    };
    let own = seconds(track.time_base, track.duration);
    let whole = read.media_info();
    let whole = seconds(whole.time_base, whole.duration);
    l.add("length", whole.or(own).map(|s| (s * 1000.0) as u64));
    if let (Some(w), Some(h)) = (v.width, v.height) {
        l.add("size", Some(format!("{w} {h}")));
    }
    l.add("video", name_of_video(v.codec));
    let sound = read.tracks().iter().find_map(|t| match &t.codec_params {
        Some(CodecParameters::Audio(a)) => Some(a),
        _ => None,
    });
    if let Some(a) = sound {
        l.add("sound", name_of_sound(a.codec).or(Some("Yes")));
        l.add("channels", a.channels.as_ref().map(|c| c.count()));
        l.add("hertz", a.sample_rate);
    }
    l.add("rate", rate(&mut *read, &track));
    true
}

/// Pictures in a thousand seconds, going by when the first ones are shown.
fn rate(read: &mut dyn FormatReader, track: &Track) -> Option<u64> {
    let mut at = vec![];
    for _ in 0..400 {
        let Ok(Some(p)) = read.next_packet() else {
            break;
        };
        if p.track_id == track.id {
            at.push(track.time_base?.calc_time(p.pts)?.as_secs_f64());
        }
        if at.len() == 40 {
            break;
        }
    }
    // They come in the order in which they are unpacked, so among the last some are missing.
    at.sort_by(f64::total_cmp);
    at.truncate(at.len().saturating_sub(8));
    // Some programs move the very first a little.
    let at = at.get(1..)?;
    let long = at.last()? - at.first()?;
    (at.len() > 1 && long > 0.0).then(|| ((at.len() - 1) as f64 / long * 1000.0) as u64)
}

fn name_of_video(c: VideoCodecId) -> Option<&'static str> {
    Some(match c {
        CODEC_ID_H264 => "H.264",
        CODEC_ID_HEVC => "H.265",
        CODEC_ID_VVC => "H.266",
        CODEC_ID_AV1 => "AV1",
        CODEC_ID_VP8 => "VP8",
        CODEC_ID_VP9 => "VP9",
        CODEC_ID_MPEG4 => "MPEG-4",
        CODEC_ID_MPEG2 => "MPEG-2",
        CODEC_ID_MPEG1 => "MPEG-1",
        CODEC_ID_MJPEG => "Motion JPEG",
        CODEC_ID_THEORA => "Theora",
        _ => return None,
    })
}

fn name_of_sound(c: AudioCodecId) -> Option<&'static str> {
    Some(match c {
        CODEC_ID_AAC => "AAC",
        CODEC_ID_MP3 => "MP3",
        CODEC_ID_OPUS => "Opus",
        CODEC_ID_VORBIS => "Vorbis",
        CODEC_ID_FLAC => "FLAC",
        CODEC_ID_ALAC => "ALAC",
        CODEC_ID_AC3 => "AC-3",
        CODEC_ID_EAC3 => "E-AC-3",
        CODEC_ID_DCA => "DTS",
        CODEC_ID_TRUEHD => "TrueHD",
        CODEC_ID_PCM_S16LE | CODEC_ID_PCM_S16BE | CODEC_ID_PCM_S24LE | CODEC_ID_PCM_S24BE => "PCM",
        _ => return None,
    })
}

/// Its first lines have a fixed place.
fn avi(mut file: Input, l: &mut Lines) -> bool {
    let mut b = [0; 72];
    if file.read_exact(&mut b).is_err() || !b.starts_with(b"RIFF") || b[8..12] != *b"AVI " {
        return false;
    }
    if b[24..28] != *b"avih" {
        return true;
    }
    let at = |n: usize| u32::from_le_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]);
    let (each, count) = (u64::from(at(32)), u64::from(at(48)));
    if each > 0 {
        l.add(
            "length",
            Some(each * count / 1000).filter(|length| *length > 0),
        );
        l.add("rate", Some(1_000_000_000 / each));
    }
    if at(64) > 0 && at(68) > 0 {
        l.add("size", Some(format!("{} {}", at(64), at(68))));
    }
    true
}

fn music(file: Input, l: &mut Lines) -> Option<Vec<u8>> {
    let probe = Probe::new(BufReader::new(file)).options(ParseOptions::new());
    let song = probe.guess_file_type().ok()?.read().ok()?;
    let p = song.properties();
    let length = p.duration().as_millis();
    l.add("length", Some(length).filter(|length| *length > 0));
    l.add(
        "sound",
        match song.file_type() {
            FileType::Aac => Some("AAC"),
            FileType::Aiff => Some("AIFF"),
            FileType::Ape => Some("Monkey's Audio"),
            FileType::Flac => Some("FLAC"),
            FileType::Mpeg => Some("MP3"),
            // Only what loses nothing has a depth.
            FileType::Mp4 => Some(p.bit_depth().map_or("AAC", |_| "ALAC")),
            FileType::Opus => Some("Opus"),
            FileType::Vorbis => Some("Vorbis"),
            FileType::Speex => Some("Speex"),
            FileType::Wav => Some("WAV"),
            FileType::WavPack => Some("WavPack"),
            _ => None,
        },
    );
    l.add("channels", p.channels());
    l.add("hertz", p.sample_rate());
    l.add("bits", p.audio_bitrate().filter(|b| *b > 0));
    let tags = song.primary_tag().into_iter().chain(song.tags());
    let tags: Vec<&Tag> = tags.collect();
    let first = |key| tags.iter().find_map(|t| t.get_string(key));
    l.add("title", tags.iter().find_map(|t| t.title()));
    l.add("artist", tags.iter().find_map(|t| t.artist()));
    l.add("album", tags.iter().find_map(|t| t.album()));
    let year = first(ItemKey::RecordingDate).or_else(|| first(ItemKey::Year));
    l.add("year", year.and_then(|y| y.get(..4)));
    let all = || tags.iter().flat_map(|t| t.pictures());
    let front = all().find(|p| p.pic_type() == PictureType::CoverFront);
    front.or_else(|| all().next()).map(|p| p.data().to_vec())
}
