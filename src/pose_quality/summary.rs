//! Numeric-only deterministic output. Recording metadata never reaches this layer.

use std::io::{self, Write};

pub fn write(report: &super::Report, out: &mut impl Write) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, report).map_err(io::Error::other)?;
    writeln!(out)
}
