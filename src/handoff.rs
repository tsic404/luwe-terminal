use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::directory::{
    self, DirectoryFacts, LocationReference, LockedDirectory, MountIdentity, ObjectIdentity,
    VolumeId,
};
use crate::error::{HandoffError, TerminalError};
use crate::ids::{CallerId, LoginId, RequestId, TabId, WindowId};
use crate::pty::{ShellCommand, VerifiedDirectory};
use crate::window::TerminalWindow;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginContext {
    pub login: LoginId,
    pub caller: CallerId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationType {
    LocalDirectory,
    RemoteUri,
    DocumentGrant,
    Unknown,
}

/// Semantic fields from the Files handoff request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffRequest {
    pub request_id: RequestId,
    pub origin: OriginContext,
    pub location: LocationReference,
    pub location_type: LocationType,
    pub display_value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffReceipt {
    pub request_id: RequestId,
    pub login: LoginId,
    pub tab_id: TabId,
    pub child_pid: u32,
    pub directory: DirectoryFacts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffFailure {
    pub request_id: RequestId,
    pub login: LoginId,
    pub reason: HandoffError,
}

impl fmt::Display for HandoffFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "handoff {} for login {} failed: {} ({})",
            self.request_id,
            self.login,
            self.reason,
            self.reason.reason_code()
        )
    }
}

impl std::error::Error for HandoffFailure {}

/// Replaceable boundary between Session/Files and Terminal.
pub trait LocationAdapter {
    fn open_locked(&self, location: &LocationReference) -> Result<LockedDirectory, HandoffError>;
    fn volume_is_current(&self, location: &LocationReference) -> bool;
}

#[derive(Debug, Default)]
pub struct PathLocationAdapter;

impl LocationAdapter for PathLocationAdapter {
    fn open_locked(&self, location: &LocationReference) -> Result<LockedDirectory, HandoffError> {
        directory::open_locked_directory(location)
    }

    fn volume_is_current(&self, location: &LocationReference) -> bool {
        directory::default_volume_is_current(&location.volume, &location.path_binding)
    }
}

/// Build a local-directory handoff request, modelling Files locking the object
/// at the moment the user chose the action.
pub fn local_handoff_request(
    login: LoginId,
    caller: CallerId,
    request_id: RequestId,
    path: &Path,
    display_value: Option<String>,
) -> Result<HandoffRequest, HandoffError> {
    let location = directory::capture_location(path, "path")?;
    Ok(HandoffRequest {
        request_id,
        origin: OriginContext { login, caller },
        location,
        location_type: LocationType::LocalDirectory,
        display_value,
    })
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    caller: CallerId,
    path: PathBuf,
    object: ObjectIdentity,
    mount: MountIdentity,
    volume: VolumeId,
    location_type: LocationType,
    outcome: RecordedOutcome,
}

#[derive(Debug, Clone)]
enum RecordedOutcome {
    Success(HandoffReceipt),
    Failure(HandoffFailure),
}

/// Backend service that owns login-scoped windows and routes Files handoffs.
pub struct TerminalService {
    adapter: Box<dyn LocationAdapter>,
    shell: ShellCommand,
    windows: HashMap<LoginId, TerminalWindow>,
    requests: HashMap<(LoginId, RequestId), RecordedRequest>,
    next_window_id: u64,
}

impl TerminalService {
    pub fn new(adapter: Box<dyn LocationAdapter>) -> Self {
        Self {
            adapter,
            shell: ShellCommand::user_shell(),
            windows: HashMap::new(),
            requests: HashMap::new(),
            next_window_id: 1,
        }
    }

    pub fn set_shell(&mut self, shell: ShellCommand) {
        self.shell = shell.clone();
        for window in self.windows.values_mut() {
            window.set_shell(shell.clone());
        }
    }

    pub fn shell(&self) -> &ShellCommand {
        &self.shell
    }

    pub fn open_window(&mut self, login: LoginId) -> WindowId {
        if let Some(window) = self.windows.get(&login) {
            return window.id();
        }
        let id = WindowId(self.next_window_id);
        self.next_window_id += 1;
        let window = TerminalWindow::new(id, login.clone(), self.shell.clone());
        self.windows.insert(login, window);
        id
    }

    pub fn window(&self, id: WindowId) -> Option<&TerminalWindow> {
        self.windows.values().find(|window| window.id() == id)
    }

    pub fn window_mut(&mut self, id: WindowId) -> Option<&mut TerminalWindow> {
        self.windows.values_mut().find(|window| window.id() == id)
    }

    pub fn window_for_login(&self, login: &LoginId) -> Option<&TerminalWindow> {
        self.windows.get(login)
    }

    pub fn window_for_login_mut(&mut self, login: &LoginId) -> Option<&mut TerminalWindow> {
        self.windows.get_mut(login)
    }

    pub fn open_shell(
        &mut self,
        window_id: WindowId,
        cwd: Option<PathBuf>,
    ) -> Result<TabId, TerminalError> {
        let window = self
            .window_mut(window_id)
            .ok_or(TerminalError::WindowNotFound(window_id))?;
        Ok(window.open_shell_tab(cwd))
    }

    pub fn dispatch_handoff(
        &mut self,
        request: HandoffRequest,
    ) -> Result<HandoffReceipt, HandoffFailure> {
        let key = (request.origin.login.clone(), request.request_id.clone());
        if let Some(recorded) = self.requests.get(&key) {
            if recorded.caller == request.origin.caller
                && recorded.location_type == request.location_type
                && recorded.path == request.location.path_binding
                && recorded.object == request.location.object
                && recorded.mount == request.location.mount
                && recorded.volume == request.location.volume
            {
                return match &recorded.outcome {
                    RecordedOutcome::Success(receipt) => Ok(receipt.clone()),
                    RecordedOutcome::Failure(failure) => Err(failure.clone()),
                };
            }
            return Err(Self::failure(&request, HandoffError::RequestConflict));
        }

        if request.location_type != LocationType::LocalDirectory {
            return Err(self.record_failure(&request, HandoffError::UnsupportedLocationType));
        }
        if request.location.path_binding.as_os_str().is_empty() {
            return Err(self.record_failure(&request, HandoffError::LocationUnverified));
        }

        if !self.windows.contains_key(&request.origin.login) {
            return Err(self.record_failure(&request, HandoffError::CannotOpenInSession));
        }

        let locked = match self.adapter.open_locked(&request.location) {
            Ok(locked) => locked,
            Err(error) => return Err(self.record_failure(&request, error)),
        };
        let volume_is_current = self.adapter.volume_is_current(&request.location);
        let facts =
            match directory::verify_locked_directory(&locked, &request.location, volume_is_current)
            {
                Ok(facts) => facts,
                Err(error) => return Err(self.record_failure(&request, error)),
            };

        let verified = VerifiedDirectory {
            fd: locked.fd,
            facts: facts.clone(),
        };
        let title = facts.path.to_string_lossy().into_owned();
        let started = match self.windows.get_mut(&request.origin.login) {
            Some(window) => window.open_verified_tab(verified, title),
            None => Err(HandoffError::CannotOpenInSession),
        };
        let (tab_id, child_pid) = match started {
            Ok(started) => started,
            Err(error) => return Err(self.record_failure(&request, error)),
        };

        let receipt = HandoffReceipt {
            request_id: request.request_id.clone(),
            login: request.origin.login.clone(),
            tab_id,
            child_pid,
            directory: facts,
        };
        self.requests.insert(
            key,
            RecordedRequest {
                caller: request.origin.caller.clone(),
                path: request.location.path_binding.clone(),
                object: request.location.object,
                mount: request.location.mount,
                volume: request.location.volume,
                location_type: request.location_type,
                outcome: RecordedOutcome::Success(receipt.clone()),
            },
        );
        Ok(receipt)
    }

    fn record_failure(&mut self, request: &HandoffRequest, reason: HandoffError) -> HandoffFailure {
        let failure = Self::failure(request, reason);
        self.requests.insert(
            (request.origin.login.clone(), request.request_id.clone()),
            RecordedRequest {
                caller: request.origin.caller.clone(),
                path: request.location.path_binding.clone(),
                object: request.location.object,
                mount: request.location.mount,
                volume: request.location.volume,
                location_type: request.location_type,
                outcome: RecordedOutcome::Failure(failure.clone()),
            },
        );
        failure
    }

    fn failure(request: &HandoffRequest, reason: HandoffError) -> HandoffFailure {
        HandoffFailure {
            request_id: request.request_id.clone(),
            login: request.origin.login.clone(),
            reason,
        }
    }
}
