//! Other computers, reached through the system's own `ssh`. No private key is read here.
mod connect;
mod hosts;
mod question;
pub use connect::{connect, Connection, End, Event, Failure, Reply};
pub use hosts::{from_config, settings, user_config, Address, Settings};
pub use question::Question;

/// Tells the helper where to bring a question.
pub const ASK: &str = "FILEMANAGER_ASK";
