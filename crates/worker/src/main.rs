//! Reads one file, given as its input, inside a sandbox. See the library beside it.
mod archives;
mod documents;
mod facts;
mod media;
mod pages;
mod pictures;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["text", most] => {
            let Ok(most) = most.parse() else {
                return ExitCode::from(2);
            };
            worker::serve(worker::MOST_INPUT, |file| documents::text(file, most)).into()
        }
        ["facts", most] => {
            let Ok(most) = most.parse() else {
                return ExitCode::from(2);
            };
            worker::serve(most, facts::facts).into()
        }
        ["media", side] => {
            let Ok(side) = side.parse() else {
                return ExitCode::from(2);
            };
            worker::serve_open(worker::MOST_TIME.as_secs(), |file, out| {
                media::media(file, side, out)
            })
            .into()
        }
        ["still", at, side] => {
            let (Ok(at), Ok(side)) = (at.parse(), side.parse()) else {
                return ExitCode::from(2);
            };
            worker::still::become_ffmpeg(at, side).into()
        }
        ["list", most, seconds] => {
            let (Ok(most), Ok(seconds)) = (most.parse(), seconds.parse()) else {
                return ExitCode::from(2);
            };
            worker::serve_open(worker::MOST_TIME.as_secs(), |file, out| {
                worker::reply(out, archives::list(file, most, seconds))
            })
            .into()
        }
        ["unpack", wanted] => {
            let Some(wanted) = worker::archive::Wanted::read(wanted) else {
                return ExitCode::from(2);
            };
            worker::serve_open(worker::archive::MOST_SECONDS, |file, out| {
                archives::unpack(file, wanted, out)
            })
            .into()
        }
        ["page", which, side] => {
            let (Ok(which), Ok(side)) = (which.parse(), side.parse()) else {
                return ExitCode::from(2);
            };
            worker::serve(worker::MOST_INPUT, |file| pages::page(file, which, side)).into()
        }
        ["picture", side] => {
            let Ok(side) = side.parse() else {
                return ExitCode::from(2);
            };
            // One of the system's own, and the last file it can open.
            let font = std::fs::read(worker::FONT).ok();
            worker::serve(worker::MOST_INPUT, |file| {
                pictures::picture(file, side, font)
            })
            .into()
        }
        _ => {
            eprintln!("The file manager starts this program by itself.");
            ExitCode::from(2)
        }
    }
}
