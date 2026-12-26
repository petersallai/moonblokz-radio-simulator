//! Log capture for routing the log lines of simulated nodes to per-node log streams.
//!
//! No log record contains the node's own identifier (DEC-626). Each node's tasks
//! run in `moonblokz_radio_lib::node_scope::in_node`, so the logger asks which
//! node is running, puts `[node_id]` in front of the printed text, and buffers
//! the line for that node's log history.

use embassy_time::Instant;
use log::{Level, Log, Metadata, Record};
use moonblokz_radio_lib::node_scope::current_node;
use std::collections::VecDeque;
use std::sync::Mutex;

use super::types::LogLevel;

/// Maximum number of log entries to buffer before they're consumed.
const LOG_BUFFER_CAPACITY: usize = 10000;

/// A captured log entry of one node.
#[derive(Clone)]
pub struct CapturedLogEntry {
    pub node_id: u32,
    pub timestamp: Instant,
    pub content: String,
    pub level: LogLevel,
}

/// Global buffer for captured log entries.
static CAPTURED_LOGS: Mutex<Option<VecDeque<CapturedLogEntry>>> = Mutex::new(None);

/// Initialize the log capture buffer.
pub fn init_log_capture() {
    let mut guard = CAPTURED_LOGS.lock().unwrap();
    *guard = Some(VecDeque::with_capacity(LOG_BUFFER_CAPACITY));
}

/// Drain all captured log entries from the buffer.
pub fn drain_captured_logs() -> Vec<CapturedLogEntry> {
    let mut guard = CAPTURED_LOGS.lock().unwrap();
    if let Some(buffer) = guard.as_mut() {
        buffer.drain(..).collect()
    } else {
        Vec::new()
    }
}

/// Push a captured log entry to the buffer.
fn push_log_entry(entry: CapturedLogEntry) {
    let mut guard = CAPTURED_LOGS.lock().unwrap();
    if let Some(buffer) = guard.as_mut() {
        if buffer.len() >= LOG_BUFFER_CAPACITY {
            buffer.pop_front();
        }
        buffer.push_back(entry);
    }
}

/// Convert log::Level to our LogLevel enum.
fn convert_level(level: Level) -> LogLevel {
    match level {
        Level::Error => LogLevel::Error,
        Level::Warn => LogLevel::Warn,
        Level::Info => LogLevel::Info,
        Level::Debug => LogLevel::Debug,
        Level::Trace => LogLevel::Trace,
    }
}

/// A tee logger that forwards to the original logger and captures the nodes' logs.
pub struct TeeLogger {
    inner: env_logger::Logger,
}

impl TeeLogger {
    pub fn new(inner: env_logger::Logger) -> Self {
        Self { inner }
    }

    /// Get the maximum log level filter from the inner logger.
    pub fn filter(&self) -> log::LevelFilter {
        self.inner.filter()
    }
}

impl Log for TeeLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        self.inner.enabled(metadata)
    }

    fn log(&self, record: &Record) {
        let Some(node_id) = current_node() else {
            return self.inner.log(record);
        };
        self.inner.log(
            &Record::builder()
                .metadata(record.metadata().clone())
                .args(format_args!("[{}] {}", node_id, record.args()))
                .build(),
        );
        push_log_entry(CapturedLogEntry {
            node_id,
            timestamp: Instant::now(),
            content: record.args().to_string(),
            level: convert_level(record.level()),
        });
    }

    fn flush(&self) {
        self.inner.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moonblokz_radio_lib::node_scope::in_node;
    use std::io::Write;
    use std::sync::Arc;

    #[derive(Clone, Default)]
    struct Printed(Arc<Mutex<Vec<u8>>>);

    impl Write for Printed {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The printed line has the identifier in front of its text, the buffered
    /// one beside it, and a line outside a node has none.
    #[test]
    fn a_nodes_line_is_printed_with_its_identifier_and_captured() {
        init_log_capture();
        let printed = Printed::default();
        let logger = TeeLogger::new(
            env_logger::Builder::new()
                .filter_level(log::LevelFilter::Trace)
                .target(env_logger::Target::Pipe(Box::new(printed.clone())))
                .build(),
        );
        let line = |text: &str| {
            logger.log(
                &Record::builder()
                    .level(Level::Info)
                    .module_path(Some("moonblokz_radio_lib::rx_handler"))
                    .target("moonblokz_radio_lib::rx_handler")
                    .args(format_args!("{text}"))
                    .build(),
            )
        };
        embassy_futures::block_on(in_node(49, async { line("RX handler task started") }));
        line("no node");

        let captured = drain_captured_logs();
        assert_eq!(captured.len(), 1);
        assert_eq!(captured[0].node_id, 49);
        assert_eq!(captured[0].content, "RX handler task started");

        let printed = String::from_utf8(printed.0.lock().unwrap().clone()).unwrap();
        let mut lines = printed.lines();
        let line = lines.next().unwrap();
        assert!(
            line.ends_with("INFO  moonblokz_radio_lib::rx_handler] [49] RX handler task started"),
            "{line}"
        );
        assert!(lines.next().unwrap().ends_with("] no node"));
    }
}
