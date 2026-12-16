//! Typed motion records and bounded, read-only session analysis.

pub mod command;
mod reader;
mod row;
pub mod summary;
mod types;

pub use reader::{ReadError, ReadStats, Reader, Record};
pub use row::{ParseError, ParsedLine, parse_line};
pub use types::*;
