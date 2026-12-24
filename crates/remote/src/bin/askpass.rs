//! `ssh` starts this program with a question. It hands the question to the file manager over a
//! private socket and prints the answer.
use rustix::process::{setrlimit, Resource, Rlimit};
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::unix::{ffi::OsStrExt, net::UnixStream},
    process::ExitCode,
};
use zeroize::Zeroizing;

fn ask() -> io::Result<bool> {
    // A crash must not leave an answer on the drive.
    let none = Rlimit {
        current: Some(0),
        maximum: Some(0),
    };
    setrlimit(Resource::Core, none)?;
    let (Some(socket), Some(question)) =
        (std::env::var_os(remote::ASK), std::env::args_os().nth(1))
    else {
        return Err(io::Error::other(
            "The file manager starts this program by itself.",
        ));
    };
    let mut s = UnixStream::connect(socket)?;
    let hint = std::env::var_os("SSH_ASKPASS_PROMPT").unwrap_or_default();
    let from = std::os::unix::process::parent_id().to_string();
    let all = [from.as_bytes(), hint.as_bytes(), question.as_bytes()];
    s.write_all(&all.join(&b'\n'))?;
    s.shutdown(Shutdown::Write)?;
    // Large enough from the start: a buffer that grows leaves copies behind.
    let mut answer = Zeroizing::new([0u8; 4096]);
    let mut n = 0;
    while n < answer.len() {
        match s.read(&mut answer[n..])? {
            0 => break,
            more => n += more,
        }
    }
    // An `=` stands first, so that an empty answer is not taken for none.
    let Some((b'=', text)) = answer[..n].split_first() else {
        return Ok(false);
    };
    // Not through `stdout`, which keeps a copy.
    let mut all = Zeroizing::new(Vec::with_capacity(text.len() + 1));
    all.extend_from_slice(text);
    all.push(b'\n');
    rustix::io::write(rustix::stdio::stdout(), &all)?;
    Ok(true)
}

fn main() -> ExitCode {
    match ask() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
