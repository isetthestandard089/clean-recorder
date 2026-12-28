//! Everything that depends on the operating system. On Linux and with the feature `sample` there
//! is only sample data, so the user interface can be viewed with several displays anywhere.

#[cfg(all(windows, not(feature = "sample")))]
mod windows;
// Not needed by the sample data, but always part of the build on Windows.
#[cfg(all(windows, feature = "sample"))]
use ::windows as _;
#[cfg(all(windows, not(feature = "sample")))]
pub use windows::*;

#[cfg(any(not(windows), feature = "sample"))]
mod stub;
#[cfg(any(not(windows), feature = "sample"))]
pub use stub::*;
