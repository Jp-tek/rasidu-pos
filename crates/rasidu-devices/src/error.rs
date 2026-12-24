//! The error type of this crate.

/// An error from a printer transport or from the browser open step.
#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    /// The target is empty or has an incorrect format.
    #[error("invalid printer target: {0}")]
    InvalidTarget(String),
    /// The system has no printer queue with this name.
    #[error("printer not found: {0}")]
    PrinterNotFound(String),
    /// A read, write, connect or process start failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    /// The network printer did not answer in time.
    #[error("timed out: {0}")]
    Timeout(String),
    /// An external command (lp, open, xdg-open, cmd) failed.
    #[error("command failed: {0}")]
    Command(String),
    /// A Windows spooler call failed. `code` is the Win32 error code.
    #[error("Windows spooler call {call} failed with error code {code}")]
    Spooler { call: &'static str, code: u32 },
    /// The operation is not available on this system.
    #[error("not supported: {0}")]
    Unsupported(String),
}
