//! Reads one file, given as its input, inside a sandbox. See the library beside it.
mod documents;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["text", most] => {
            let Ok(most) = most.parse() else {
                return ExitCode::from(2);
            };
            worker::serve(|file| documents::text(file, most)).into()
        }
        _ => {
            eprintln!("The file manager starts this program by itself.");
            ExitCode::from(2)
        }
    }
}
