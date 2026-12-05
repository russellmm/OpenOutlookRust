//! Errors. The C engine returns negative `OPST_E_*` codes plus a per-thread message; here each code is an [`Error`] variant that
//! carries its message. `code()` gives the C value so results can be compared with the C engine.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Io,
    Format,
    Unsupported,
    NotFound,
    NoMem,
    Arg,
    State,
    Refused,
}

impl Kind {
    pub fn code(self) -> i32 {
        match self {
            Kind::Io => -1,
            Kind::Format => -2,
            Kind::Unsupported => -3,
            Kind::NotFound => -4,
            Kind::NoMem => -5,
            Kind::Arg => -6,
            Kind::State => -7,
            Kind::Refused => -8,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
}

impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Error { kind, message: message.into() }
    }
    pub fn code(&self) -> i32 {
        self.kind.code()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let k = match self.kind {
            Kind::Io => "I/O error",
            Kind::Format => "format error",
            Kind::Unsupported => "unsupported",
            Kind::NotFound => "not found",
            Kind::NoMem => "out of memory",
            Kind::Arg => "invalid argument",
            Kind::State => "invalid state",
            Kind::Refused => "refused",
        };
        write!(f, "openpst {k} ({}): {}", self.code(), self.message)
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

macro_rules! err {
    ($kind:ident, $($arg:tt)*) => {
        $crate::error::Error::new($crate::error::Kind::$kind, format!($($arg)*))
    };
}
pub(crate) use err;

macro_rules! bail {
    ($kind:ident, $($arg:tt)*) => {
        return Err($crate::error::err!($kind, $($arg)*))
    };
}
pub(crate) use bail;
