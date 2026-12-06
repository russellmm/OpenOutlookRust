//! OpenPST in Rust: reads and edits Outlook Unicode PST files (MS-PST) in place.
//!
//! A port of the original OpenOutlook C11 engine with the same behaviour and file layout decisions; until v0.1.16 the two were
//! compared byte for byte in this repo. Test hooks: `OPST_TEST_RANDOM=1` (fixed random stream), `OPST_TEST_NOW` (fixed clock).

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
