//! Everything that depends on the operating system. On Linux there is only sample
//! data, so the user interface can be viewed there.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::*;

#[cfg(not(windows))]
mod stub;
#[cfg(not(windows))]
pub use stub::*;
