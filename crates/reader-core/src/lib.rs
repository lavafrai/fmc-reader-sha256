#![no_std]

pub use reader_layout::{Search, SearchStep, fold};
mod scroll;
mod window;

pub use scroll::{Motion, ScrollController, ScrollPosition};
pub use window::{LineWindow, MAX_ROWS, Slot, Step};
