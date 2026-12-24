//! Camera data and size of a picture, artist and album of music. Runs only inside the sandbox.
use exif::{In, Tag, Value};
use lofty::{config::ParseOptions, file::TaggedFileExt, probe::Probe, tag::Accessor, tag::ItemKey};
use std::{fmt::Write, io::Cursor};
use worker::Answer;

/// Letters of a tag. More are no name.
const MOST_NAME: usize = 400;

/// What is not there or damaged is left out: such a file is still a picture or music.
pub fn facts(file: Vec<u8>) -> Answer {
    let mut out = String::new();
    match exif::Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut Cursor::new(&file))
        .or_else(|e| e.distill_partial_result(|_| {}))
    {
        Ok(data) => photo(&data, &mut out),
        Err(_) => music(&file, &mut out),
    }
    if let Ok(s) = imagesize::blob_size(&file) {
        let _ = writeln!(out, "size {} {}", s.width, s.height);
    }
    Ok((out.into_bytes(), false))
}

fn photo(data: &exif::Exif, out: &mut String) {
    let text = |tag| match &data.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(parts) => parts.first().filter(|t| t.iter().any(|b| *b > b' ')),
        _ => None,
    };
    if text(Tag::Make).or(text(Tag::Model)).is_some() {
        out.push_str("camera yes\n");
    }
    let taken = text(Tag::DateTimeOriginal).and_then(|t| exif::DateTime::from_ascii(t).ok());
    if let Some(t) = taken {
        let _ = writeln!(out, "year {}", t.year);
    }
}

fn music(file: &[u8], out: &mut String) {
    let how = ParseOptions::new()
        .read_properties(false)
        .read_cover_art(false);
    let probe = Probe::new(Cursor::new(file)).options(how).guess_file_type();
    let Some(song) = probe.ok().and_then(|p| p.read().ok()) else {
        return;
    };
    let Some(tag) = song.primary_tag().or(song.first_tag()) else {
        return;
    };
    // Otherwise an album with guests would end in many folders.
    let artist = tag.get_string(ItemKey::AlbumArtist).map(str::to_owned);
    let artist = artist.or(tag.artist().map(Into::into));
    for (what, name) in [("artist", artist), ("album", tag.album().map(Into::into))] {
        let name: String = name.unwrap_or_default().chars().take(MOST_NAME).collect();
        let name = name.replace(|c: char| c.is_control(), " ");
        if !name.trim().is_empty() {
            let _ = writeln!(out, "{what} {}", name.trim());
        }
    }
}
