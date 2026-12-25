//! Unpacks pictures and draws SVG files. Runs only inside the sandbox.
use image::{
    metadata::Orientation, DynamicImage, ImageDecoder, ImageError, ImageReader, Limits, RgbaImage,
};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg,
};
use std::{io::Cursor, sync::Arc};
use worker::Answer;

/// Bytes of a picture when unpacked. All memory is 1 GB.
const MOST: u64 = 600_000_000;
const UNKNOWN: &str = "is of a kind that cannot be shown yet";

pub fn picture(file: Vec<u8>, side: u16, font: Option<Vec<u8>>) -> Answer {
    let side = u32::from(side);
    let reader = ImageReader::new(Cursor::new(&file)).with_guessed_format();
    let mut reader = reader.map_err(|e| e.to_string())?;
    let (full, small) = if reader.format().is_some() {
        let mut limits = Limits::no_limits();
        limits.max_alloc = Some(MOST);
        reader.limits(limits);
        unpack(reader, side).map_err(|e| match e {
            ImageError::Limits(_) => "is too large when unpacked".to_owned(),
            ImageError::Unsupported(_) => UNKNOWN.to_owned(),
            _ => "is damaged".to_owned(),
        })?
    } else {
        draw(&file, side, font)?
    };
    let mut out = vec![];
    for n in [full.0, full.1, small.width(), small.height()] {
        out.extend(n.to_le_bytes());
    }
    out.push(u8::from(moving(&file)));
    out.extend(small.as_raw());
    Ok((out, false))
}

type Two = ((u32, u32), RgbaImage);

fn unpack(reader: ImageReader<Cursor<&Vec<u8>>>, side: u32) -> Result<Two, ImageError> {
    let mut decoder = reader.into_decoder()?;
    if decoder.total_bytes() > MOST {
        let kind = image::error::LimitErrorKind::InsufficientMemory;
        return Err(ImageError::Limits(image::error::LimitError::from_kind(
            kind,
        )));
    }
    // Cameras write which side is up.
    let turned = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut pic = DynamicImage::from_decoder(decoder)?;
    let mut full = (pic.width(), pic.height());
    if full.0.max(full.1) > side {
        pic = pic.thumbnail(side, side);
    }
    let before = pic.width();
    pic.apply_orientation(turned);
    let on_its_side = matches!(
        turned,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    );
    if on_its_side {
        full = (full.1, full.0);
    }
    debug_assert!(!on_its_side || pic.height() == before);
    Ok((full, pic.into_rgba8()))
}

/// Only a first look: what makes the picture move is written near the front.
fn moving(file: &[u8]) -> bool {
    let has = |mark: &[u8]| {
        file[..file.len().min(4096)]
            .windows(mark.len())
            .any(|w| w == mark)
    };
    match file {
        [b'G', b'I', b'F', ..] => has(b"NETSCAPE2.0"),
        [b'R', b'I', b'F', b'F', ..] => has(b"ANIM"),
        [0x89, b'P', b'N', b'G', ..] => has(b"acTL"),
        _ => false,
    }
}

fn draw(file: &[u8], side: u32, font: Option<Vec<u8>>) -> Result<Two, String> {
    // Text or packed text; anything else is a picture of an unknown kind.
    let start = file.strip_prefix(b"\xef\xbb\xbf").unwrap_or(file);
    if !start.trim_ascii_start().starts_with(b"<") && !file.starts_with(b"\x1f\x8b") {
        return Err(UNKNOWN.into());
    }
    let mut how = usvg::Options::default();
    // Pictures inside the file itself are fine. Others are not looked for.
    how.image_href_resolver.resolve_string = Box::new(|_, _| None);
    if let Some(font) = font {
        let fonts = Arc::make_mut(&mut how.fontdb);
        fonts.load_font_data(font);
        let name = fonts.faces().next().map(|f| f.families[0].0.clone());
        if let Some(name) = name {
            fonts.set_sans_serif_family(&name);
            fonts.set_serif_family(&name);
            fonts.set_monospace_family(&name);
            how.font_family = name;
        }
    }
    let tree = usvg::Tree::from_data(file, &how).map_err(|_| "is damaged")?;
    let (w, h) = (tree.size().width(), tree.size().height());
    // Drawings have no size of their own that matters, so small ones become larger.
    let scale = (side as f32 / w.max(h)).min(16.0);
    let to = |n: f32| ((n * scale).round() as u32).clamp(1, side);
    let mut pic = Pixmap::new(to(w), to(h)).ok_or("is too large")?;
    let at = Transform::from_scale(scale, scale);
    resvg::render(&tree, at, &mut pic.as_mut());
    let (width, height) = (pic.width(), pic.height());
    let points = pic.take_demultiplied();
    let pic = RgbaImage::from_raw(width, height, points).ok_or("is too large")?;
    let whole = |n: f32| (n.round() as u32).max(1);
    Ok(((whole(w), whole(h)), pic))
}
