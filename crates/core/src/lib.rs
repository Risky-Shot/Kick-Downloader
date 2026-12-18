//! Core job types, checked time arithmetic, lifecycle and typed errors.

pub mod error;
pub mod lifecycle;
pub mod model;
pub mod redact;
pub mod time;

pub use error::{AppError, ErrorKind, Result};
pub use lifecycle::{JobState, StateMachine};
pub use model::{
    Container, EngineRequest, OutputMode, ProgressEvent, Quality, TimeRange, TrimMode,
};
pub use redact::redact_url;
pub use time::{format_time_us, parse_range_arg, parse_time_us};
