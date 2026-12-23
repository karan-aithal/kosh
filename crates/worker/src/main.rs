//! Reads one file, given as its input, inside a sandbox. See the library beside it.
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["text", most] => {
            let Ok(most) = most.parse() else {
                return ExitCode::from(2);
            };
            worker::serve(|file| text(file, most)).into()
        }
        _ => {
            eprintln!("The file manager starts this program by itself.");
            ExitCode::from(2)
        }
    }
}

/// PDF and Office files come with P2-09.
fn text(file: Vec<u8>, most: usize) -> worker::Answer {
    let text = String::from_utf8(file).map_err(|_| "not a known kind of document")?;
    let end = text.floor_char_boundary(most);
    Ok((text.as_bytes()[..end].to_vec(), end < text.len()))
}
