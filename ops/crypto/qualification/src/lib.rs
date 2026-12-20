//! Conformance checks with public or disposable fixtures.
use std::io::Write;

pub mod paired;

/// # Errors
/// Returns an error if the conformance result cannot be written.
pub fn report(data: &serde_json::Value) -> Result<(), &'static str> {
    let mut output = std::io::stdout().lock();
    writeln!(output, "{data}").map_err(|_| "output")?;
    output.flush().map_err(|_| "flush")
}
