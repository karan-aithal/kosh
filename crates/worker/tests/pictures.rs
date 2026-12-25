//! Pictures made here, unpacked by the real worker in its sandbox.
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use std::{fs, fs::File, io::Cursor, path::PathBuf, sync::atomic::AtomicU32, time::Instant};
use worker::{Picture, Trouble};

fn see(bytes: &[u8], side: u16) -> Result<Picture, Trouble> {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("pictures-{}-{n}", std::process::id()));
    fs::write(&path, bytes).unwrap();
    let file = File::open(&path).unwrap();
    fs::remove_file(path).unwrap();
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_worker"));
    worker::picture(&worker, file, side, &|| false)
}

/// Red at the left, blue at the right.
fn two(w: u32, h: u32) -> DynamicImage {
    let color = |x| {
        if x < w / 2 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        }
    };
    RgbaImage::from_fn(w, h, |x, _| Rgba(color(x))).into()
}

fn write(pic: &DynamicImage, kind: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(vec![]);
    let rgb = matches!(kind, ImageFormat::Jpeg | ImageFormat::Pnm);
    let rgb = rgb.then(|| DynamicImage::from(pic.to_rgb8()));
    rgb.as_ref()
        .unwrap_or(pic)
        .write_to(&mut out, kind)
        .unwrap();
    out.into_inner()
}

fn at(p: &Picture, x: u32, y: u32) -> [u8; 4] {
    let i = (y * p.size.0 + x) as usize * 4;
    p.points[i..i + 4].try_into().unwrap()
}
fn red(c: [u8; 4]) -> bool {
    c[0] > 200 && c[1] < 60 && c[2] < 60 && c[3] == 255
}
fn blue(c: [u8; 4]) -> bool {
    c[2] > 200 && c[1] < 60 && c[0] < 60 && c[3] == 255
}

#[test]
fn every_kind_is_unpacked_and_made_small() {
    use ImageFormat::{Bmp, Gif, Ico, Jpeg, Png, Pnm, Tiff, WebP};
    for kind in [Bmp, Gif, Ico, Jpeg, Png, Pnm, Tiff, WebP] {
        let file = write(&two(200, 100), kind);
        for (side, size) in [(50, (50, 25)), (1000, (200, 100))] {
            let p = see(&file, side).unwrap_or_else(|e| panic!("{kind:?}: {e:?}"));
            assert_eq!(
                (p.full, p.size, p.moving),
                ((200, 100), size, false),
                "{kind:?}"
            );
            assert!(red(at(&p, 3, 3)) && blue(at(&p, size.0 - 3, 3)), "{kind:?}");
        }
    }
}

#[test]
fn a_photo_is_turned_the_right_way_up() {
    let mut file = write(&two(200, 100), ImageFormat::Jpeg);
    // "Turn it clockwise by a quarter."
    let mut mark =
        b"\xff\xe1\0\x22Exif\0\0MM\0\x2a\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
    mark.extend(b"\0\x06\0\0\0\0\0\0");
    file.splice(2..2, mark);
    let p = see(&file, 100).unwrap();
    assert_eq!((p.full, p.size), ((100, 200), (50, 100)));
    assert!(red(at(&p, 25, 5)) && blue(at(&p, 25, 95)));
}

#[test]
fn drawings_see_no_other_file_and_have_letters() {
    let svg = |inner: &str| {
        let head = "<svg xmlns='http://www.w3.org/2000/svg' width='40' height='20' \
                    xmlns:xlink='http://www.w3.org/1999/xlink'>";
        format!("{head}{inner}</svg>").into_bytes()
    };
    let p = see(&svg("<rect width='20' height='20' fill='red'/>"), 80).unwrap();
    assert_eq!((p.full, p.size), ((40, 20), (80, 40)));
    assert!(red(at(&p, 10, 10)) && at(&p, 60, 10)[3] == 0);

    let empty = |inner: &str| {
        let p = see(&svg(inner), 80).unwrap();
        p.points.chunks(4).all(|p| p[3] == 0)
    };
    assert!(
        !empty("<text y='15'>Hello</text>"),
        "needs a font of the system"
    );
    let png = write(&two(20, 20), ImageFormat::Png);
    let dir = std::env::temp_dir().join(format!("pictures-out-{}.png", std::process::id()));
    fs::write(&dir, &png).unwrap();
    for from in [
        dir.display().to_string(),
        format!("file://{}", dir.display()),
    ] {
        let link = format!("<image width='20' height='20' xlink:href='{from}'/>");
        assert!(empty(&link), "{from}");
    }
    fs::remove_file(&dir).unwrap();
    for link in ["/worker", "/font", "http://127.0.0.1:9/x.png"] {
        assert!(empty(&format!(
            "<image width='20' height='20' href='{link}'/>"
        )));
    }
}

#[test]
fn hostile_pictures_are_refused_and_end() {
    let unknown = see(b"\0\0\0\x18ftypheic", 100);
    assert!(matches!(unknown, Err(Trouble::Refused(why)) if why.contains("kind")));
    // Claims 100,000 by 100,000 points.
    let mut huge = write(&two(20, 10), ImageFormat::Png);
    huge[16..24].copy_from_slice(&[0, 1, 0x86, 0xa0, 0, 1, 0x86, 0xa0]);
    assert!(see(&huge, 100).is_err());
    let mut bmp = write(&two(20, 10), ImageFormat::Bmp);
    bmp[18..26].copy_from_slice(&[0, 0, 1, 0, 0, 0, 1, 0]);
    assert!(see(&bmp, 100).is_err());

    let deep = format!(
        "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'>{}",
        "<g>".repeat(200_000)
    );
    let laughs: String = (1..12)
        .map(|i| format!("<!ENTITY l{i} '{}'>", format!("&l{};", i - 1).repeat(10)))
        .collect();
    let laughs = format!("<!DOCTYPE x [<!ENTITY l0 'ha'>{laughs}]><svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><text>&l11;</text></svg>");
    for bad in [
        &b""[..],
        b"no picture",
        b"<svg",
        deep.as_bytes(),
        laughs.as_bytes(),
    ] {
        let r = see(bad, 100);
        assert!(
            r.is_err(),
            "{:?}",
            bad.escape_ascii().take(40).collect::<Vec<_>>()
        );
    }
}

/// Damage anywhere: a picture, or a refusal, but soon, and never without the sandbox.
#[test]
fn damaged_pictures_do_no_harm() {
    use ImageFormat::{Bmp, Gif, Ico, Jpeg, Png, Pnm, Tiff, WebP};
    let begun = Instant::now();
    for (n, kind) in [Bmp, Gif, Ico, Jpeg, Png, Pnm, Tiff, WebP]
        .into_iter()
        .enumerate()
    {
        let good = write(&two(60, 40), kind);
        for i in 0..12 {
            let mut bad = good.clone();
            let mut at = (n * 31 + i * 7919) % 97;
            while at < bad.len() {
                bad[at] = bad[at].wrapping_mul(31).wrapping_add(i as u8 | 1);
                at += 97 + i * 50;
            }
            bad.truncate(bad.len() - i * bad.len() / 24);
            match see(&bad, 64) {
                Ok(p) => assert_eq!(p.points.len() as u32, p.size.0 * p.size.1 * 4),
                Err(Trouble::Refused(_) | Trouble::Crashed) => {}
                Err(e) => panic!("{kind:?} {i}: {e:?}"),
            }
        }
    }
    assert!(begun.elapsed().as_secs() < 60);
}
