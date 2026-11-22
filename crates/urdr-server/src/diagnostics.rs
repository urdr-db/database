//! The server's diagnostic log (decision `diagnostic-log`): what the
//! server itself does and what goes wrong, such as starting, opening the
//! databases, a listener that cannot accept or a log file that cannot be
//! written. It goes to standard error, where `systemd` and container
//! runtimes collect it.
//!
//! This is not the request log of [`crate::log`], which records every
//! login and request and which administrators read over the protocol.
//!
//! Events are written with the `tracing` macros, so lower crates can add
//! their own later without depending on this crate.

use tracing::level_filters::LevelFilter;

use crate::config::{LogFormat, LogLevel};

fn filter(level: LogLevel) -> LevelFilter {
    match level {
        LogLevel::Error => LevelFilter::ERROR,
        LogLevel::Warn => LevelFilter::WARN,
        LogLevel::Info => LevelFilter::INFO,
        LogLevel::Debug => LevelFilter::DEBUG,
        LogLevel::Trace => LevelFilter::TRACE,
    }
}

/// Sends the process's diagnostic events to standard error, as text or
/// JSON lines, keeping those at `level` or more severe. Only the first
/// call has an effect.
pub fn init(format: LogFormat, level: LogLevel) {
    let builder = tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_max_level(filter(level))
        .with_target(false);
    let _ = match format {
        LogFormat::Text => builder
            .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
            .try_init(),
        LogFormat::Json => builder
            .json()
            .flatten_event(true)
            .with_ansi(false)
            .try_init(),
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_map_in_order() {
        assert!(filter(LogLevel::Error) < filter(LogLevel::Warn));
        assert!(filter(LogLevel::Info) < filter(LogLevel::Trace));
        assert_eq!(filter(LogLevel::Info), LevelFilter::INFO);
    }
}
