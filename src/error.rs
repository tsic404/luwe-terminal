use std::fmt;
use std::io;

use crate::ids::{PreviewId, TabId, WindowId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyFailure {
    ObjectChanged,
    PathChanged,
    VolumeUnmounted,
    PermissionDenied,
}

impl fmt::Display for VerifyFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::ObjectChanged => "the pinned directory object is no longer the selected object",
            Self::PathChanged => "the path binding no longer points to the selected directory",
            Self::VolumeUnmounted => "the selected volume instance is no longer mounted",
            Self::PermissionDenied => "traversal permission for the selected directory was revoked",
        };
        f.write_str(text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyError {
    OpenFailed { errno: i32 },
    VerifyFailed { reason: VerifyFailure },
    FchdirFailed { errno: i32 },
    ExecFailed { errno: i32 },
    Io { errno: i32 },
    Closed,
    Timeout,
}

impl fmt::Display for PtyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OpenFailed { errno } => {
                write!(
                    f,
                    "failed to open a pseudo-terminal: {}",
                    io::Error::from_raw_os_error(*errno)
                )
            }
            Self::VerifyFailed { reason } => write!(f, "{reason}"),
            Self::FchdirFailed { errno } => {
                write!(
                    f,
                    "failed to enter the verified directory: {}",
                    io::Error::from_raw_os_error(*errno)
                )
            }
            Self::ExecFailed { errno } => {
                write!(
                    f,
                    "failed to start the child process: {}",
                    io::Error::from_raw_os_error(*errno)
                )
            }
            Self::Io { errno } => write!(
                f,
                "pseudo-terminal I/O failed: {}",
                io::Error::from_raw_os_error(*errno)
            ),
            Self::Closed => f.write_str("the pseudo-terminal is closed"),
            Self::Timeout => f.write_str("the pseudo-terminal did not accept input in time"),
        }
    }
}

impl std::error::Error for PtyError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandoffError {
    UnsupportedLocationType,
    LocationUnverified,
    DirectoryChanged,
    VolumeUnmounted,
    PermissionDenied,
    CannotOpenInSession,
    RequestConflict,
    TerminalStartFailed { detail: String },
}

impl HandoffError {
    pub fn reason_code(&self) -> &'static str {
        match self {
            Self::UnsupportedLocationType => "unsupported_location_type",
            Self::LocationUnverified => "location_unverified",
            Self::DirectoryChanged => "directory_changed",
            Self::VolumeUnmounted => "volume_unmounted",
            Self::PermissionDenied => "permission_denied",
            Self::CannotOpenInSession => "cannot_open_in_session",
            Self::RequestConflict => "request_conflict",
            Self::TerminalStartFailed { .. } => "terminal_start_failed",
        }
    }
}

impl fmt::Display for HandoffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedLocationType => {
                f.write_str("the location type is not a local directory")
            }
            Self::LocationUnverified => {
                f.write_str("the directory object or path binding could not be verified")
            }
            Self::DirectoryChanged => {
                f.write_str("the directory changed before the child process started")
            }
            Self::VolumeUnmounted => f.write_str("the selected volume is no longer mounted"),
            Self::PermissionDenied => {
                f.write_str("traversal permission for the directory was revoked")
            }
            Self::CannotOpenInSession => {
                f.write_str("no terminal window exists for the originating login")
            }
            Self::RequestConflict => {
                f.write_str("a request with this identifier has different parameters")
            }
            Self::TerminalStartFailed { detail } => {
                write!(f, "the terminal child process failed to start: {detail}")
            }
        }
    }
}

impl std::error::Error for HandoffError {}

impl From<PtyError> for HandoffError {
    fn from(error: PtyError) -> Self {
        match error {
            PtyError::VerifyFailed { reason } => match reason {
                VerifyFailure::ObjectChanged | VerifyFailure::PathChanged => Self::DirectoryChanged,
                VerifyFailure::VolumeUnmounted => Self::VolumeUnmounted,
                VerifyFailure::PermissionDenied => Self::PermissionDenied,
            },
            PtyError::FchdirFailed { .. } | PtyError::ExecFailed { .. } => {
                Self::TerminalStartFailed {
                    detail: error.to_string(),
                }
            }
            other => Self::TerminalStartFailed {
                detail: other.to_string(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalError {
    Pty(PtyError),
    TabNotFound(TabId),
    WindowNotFound(WindowId),
    PreviewNotFound(PreviewId),
    TabNotRunning(TabId),
    InvalidArgument(&'static str),
}

impl fmt::Display for TerminalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pty(error) => write!(f, "{error}"),
            Self::TabNotFound(id) => write!(f, "tab {id} was not found"),
            Self::WindowNotFound(id) => write!(f, "window {id} was not found"),
            Self::PreviewNotFound(id) => write!(f, "paste preview {id} was not found"),
            Self::TabNotRunning(id) => write!(f, "tab {id} has no running child process"),
            Self::InvalidArgument(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for TerminalError {}

impl From<PtyError> for TerminalError {
    fn from(error: PtyError) -> Self {
        Self::Pty(error)
    }
}
