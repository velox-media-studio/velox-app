//! Test-only shared fakes for scan, metadata and library tests.

mod cpu_time;
mod fs;
mod http;
mod scratch;

pub use cpu_time::*;
pub use fs::*;
pub use http::*;
pub use scratch::*;
