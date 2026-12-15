#![cfg_attr(not(test), no_std)]

//! Reader application state and display settings for CMF Watch Pro 2.

pub mod locale;
pub mod reader;

#[cfg(any(test, target_os = "none"))]
mod boost;
#[cfg(any(test, target_os = "none"))]
mod catalogue;
#[cfg(target_os = "none")]
mod firmware;
#[cfg(target_os = "none")]
mod nand;
#[cfg(target_os = "none")]
mod watch;

// Keep the entry point and the API table on the same SDK revision in downstream apps.
#[cfg(target_os = "none")]
pub use cmf_wp2_app::entry;
#[cfg(target_os = "none")]
pub use watch::run;

pub const DEFAULT_PX: u16 = 32;
pub const DIAMETER: u16 = 466;
