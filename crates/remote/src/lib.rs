//! Other computers, reached through the system's own `ssh`. No private key is read here.
mod hosts;
pub use hosts::{from_config, settings, user_config, Address, Settings};
