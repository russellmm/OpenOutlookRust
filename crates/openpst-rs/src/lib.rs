//! OpenPST in Rust: reads and edits Outlook Unicode PST files (MS-PST) in place.
//!
//! A port of the C11 engine in `native/openpst` with the same behaviour, file layout decisions and test hooks, so the two can be
//! compared byte for byte (`OPST_TEST_RANDOM=1`, `OPST_TEST_NOW`). The public types match the C-backed `openpst` crate.

#![forbid(unsafe_code)]

mod api;
mod check;
mod create;
mod edit;
pub mod error;
mod import;
mod ltp;
mod mpbb;
mod msg;
mod fix;
mod folders;
mod ndb;
mod npm;
mod ops;
mod platform;
pub mod rtf;
mod search;
pub mod types;
mod tmpl;
pub mod util;
mod wr;
mod xcopy;

pub use error::{Error, Kind, Result};
pub use msg::Message;
pub use ndb::{Pst, VerifyReport};
pub use platform::reset_test_random;
pub use rtf::{html_to_text, rtf_to_html, rtf_to_text};
pub use types::*;
pub use util::{filetime_to_iso, filetime_to_unix};

pub fn version() -> &'static str {
    "0.3.0"
}
