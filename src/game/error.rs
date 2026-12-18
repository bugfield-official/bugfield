//! A request the game refuses: the status the client is sent, and why and where (for the log).

use std::panic::Location;

use crate::proto::Status;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub status: Status,
    pub why: String,
    /// The source line that refused (the `ensure!` or `refuse` call), logged as `at`.
    pub at: &'static Location<'static>,
}

impl Refused {
    #[track_caller]
    pub fn new(status: Status, why: impl Into<String>) -> Self {
        Self {
            status,
            why: why.into(),
            at: Location::caller(),
        }
    }

    /// `file:line` of the refusal, for the log.
    pub fn place(&self) -> String {
        format!("{}:{}", self.at.file(), self.at.line())
    }
}

pub type HandlerResult = Result<(), Refused>;

#[track_caller]
pub fn refuse<T>(status: Status, why: impl Into<String>) -> Result<T, Refused> {
    Err(Refused::new(status, why))
}

/// `ensure!(cond, Status::X, "why {}", ...)`: refuse unless `cond` holds.
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $status:expr, $($why:tt)+) => {
        if !$cond {
            return $crate::game::error::refuse($status, format!($($why)+));
        }
    };
}
