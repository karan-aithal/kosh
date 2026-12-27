//! Other computers, reached through the system's own `ssh`, or with WebDAV. No private key is
//! read here.
mod connect;
mod dav;
mod hosts;
mod http;
mod place;
mod question;
mod sftp;
pub use connect::{connect, joining, terminal, Connection, End, Event, Failure, Reply, Way};
pub use dav::connect_web;
pub use hosts::{from_config, settings, user_config, Address, Settings};
pub use place::{above, at, name, on, shown, split, typed};
pub use question::Question;
pub use sftp::{
    count, find, for_copying, is_dir, is_open, read, set_open, size, there, Attrs, Inside, Kind,
    Reader, Sftp, Step, Walk, SAVE_EVERY,
};

/// Tells the helper where to bring a question.
pub const ASK: &str = "FILEMANAGER_ASK";

/// A crash must not leave a password on the drive. Also holds for programs started from here on.
pub fn no_dumps() -> std::io::Result<()> {
    use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
    // Not 0: that stops files, but the system still hands all memory to a crash reporter if it
    // has one, as Ubuntu does. Only for 1 the kernel leaves that out too.
    let now = getrlimit(Resource::Core);
    let one = Some(1);
    Ok(setrlimit(
        Resource::Core,
        Rlimit {
            current: one,
            ..now
        },
    )?)
}
