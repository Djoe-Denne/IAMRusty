//! Aggregate data only. The optional pipe keeps the child alive until the
//! parent has read OS counters for its own child process.
use std::io::{Read, Write};

pub mod paired;

/// # Errors
/// Rejects a broken or incomplete measurement pipe.
pub fn report(data: &serde_json::Value) -> Result<(), &'static str> {
    let mut output = std::io::stdout().lock();
    writeln!(output, "{data}").map_err(|_| "output")?;
    output.flush().map_err(|_| "flush")?;
    if std::env::var_os("OODHIVE_QUALIFY_PIPE").is_some() {
        let mut ack = [0];
        std::io::stdin()
            .read_exact(&mut ack)
            .map_err(|_| "measurement pipe")?;
        if ack != [1] {
            return Err("unconfirmed measurement");
        }
    }
    Ok(())
}
