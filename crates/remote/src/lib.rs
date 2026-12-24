//! Other computers, reached through the system's own `ssh`. No private key is read here.
mod connect;
mod hosts;
mod place;
mod question;
mod sftp;
pub use connect::{connect, Connection, End, Event, Failure, Reply};
pub use hosts::{from_config, settings, user_config, Address, Settings};
pub use place::{above, at, on, shown, split, typed};
pub use question::Question;
pub use sftp::{
    count, find, for_copying, is_dir, is_open, read, set_open, size, there, Attrs, Inside, Kind,
    Reader, Sftp, Step, Walk, SAVE_EVERY,
};

/// Tells the helper where to bring a question.
pub const ASK: &str = "FILEMANAGER_ASK";
