use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use crate::directory::DirectoryFacts;
use crate::error::TerminalError;
use crate::ids::TabId;
use crate::input::{wrap_bracketed_paste, InputContext};
use crate::pty::{
    self, CloseSummary, ExitStatus, PtyChild, ShellCommand, SpawnRequest, WorkingDirectory,
};
use crate::screen::{ScreenSnapshot, TerminalEvent, TerminalScreen};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessState {
    Running { pid: u32 },
    Exited(ExitStatus),
    FailedToStart { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessSummary {
    pub state: ProcessState,
    pub foreground_pgrp: Option<i32>,
}

pub struct Tab {
    id: TabId,
    default_title: String,
    screen: Arc<Mutex<TerminalScreen>>,
    input: InputContext,
    child: Option<PtyChild>,
    state: ProcessState,
    verified_directory: Option<DirectoryFacts>,
    initial_cwd: Option<PathBuf>,
    last_cwd: Option<PathBuf>,
}

impl Tab {
    pub(crate) fn spawn(
        id: TabId,
        default_title: String,
        command: ShellCommand,
        working_directory: WorkingDirectory,
        rows: u16,
        cols: u16,
    ) -> Result<Self, (TerminalError, u16, u16)> {
        let initial_cwd = match &working_directory {
            WorkingDirectory::Inherit => None,
            WorkingDirectory::Path(path) => Some(path.clone()),
            WorkingDirectory::Verified(verified) => Some(verified.facts.path.clone()),
        };
        let verified_directory = match &working_directory {
            WorkingDirectory::Verified(verified) => Some(verified.facts.clone()),
            _ => None,
        };
        let mut request = SpawnRequest::new(command, working_directory);
        request.rows = rows;
        request.cols = cols;
        match pty::spawn(request) {
            Ok(child) => {
                let screen = child.screen();
                let pid = child.pid();
                Ok(Self {
                    id,
                    default_title,
                    screen,
                    input: InputContext::new(),
                    child: Some(child),
                    state: ProcessState::Running { pid },
                    verified_directory,
                    initial_cwd: initial_cwd.clone(),
                    last_cwd: initial_cwd,
                })
            }
            Err(error) => Err((TerminalError::Pty(error), rows, cols)),
        }
    }

    pub(crate) fn failed(
        id: TabId,
        default_title: String,
        reason: String,
        rows: u16,
        cols: u16,
    ) -> Self {
        let mut screen = TerminalScreen::new(
            rows.max(1) as usize,
            cols.max(1) as usize,
            pty::DEFAULT_SCROLLBACK_ROWS,
        );
        screen.feed(format!("terminal start failed: {reason}\r\n").as_bytes());
        Self {
            id,
            default_title,
            screen: Arc::new(Mutex::new(screen)),
            input: InputContext::new(),
            child: None,
            state: ProcessState::FailedToStart { reason },
            verified_directory: None,
            initial_cwd: None,
            last_cwd: None,
        }
    }

    pub fn id(&self) -> TabId {
        self.id
    }

    pub fn title(&self) -> String {
        let title = lock_screen(&self.screen).title().to_string();
        if title.is_empty() {
            self.default_title.clone()
        } else {
            title
        }
    }

    pub fn default_title(&self) -> &str {
        &self.default_title
    }

    pub fn set_default_title(&mut self, title: impl Into<String>) {
        self.default_title = title.into();
    }

    pub fn process_state(&mut self) -> ProcessState {
        self.refresh_state()
    }

    pub fn process_summary(&mut self) -> ProcessSummary {
        let state = self.refresh_state();
        let foreground_pgrp = self
            .child
            .as_ref()
            .and_then(|child| child.foreground_pgrp());
        ProcessSummary {
            state,
            foreground_pgrp,
        }
    }

    pub fn pid(&self) -> Option<u32> {
        match self.state {
            ProcessState::Running { pid } => Some(pid),
            _ => None,
        }
    }

    pub fn exit_status(&self) -> Option<ExitStatus> {
        match &self.state {
            ProcessState::Exited(status) => Some(status.clone()),
            _ => None,
        }
    }

    pub fn is_running(&mut self) -> bool {
        matches!(self.refresh_state(), ProcessState::Running { .. })
    }

    /// A tab with a live child requires confirmation before it can be closed.
    pub fn is_busy(&mut self) -> bool {
        self.is_running()
    }

    pub fn refresh_state(&mut self) -> ProcessState {
        if matches!(self.state, ProcessState::Running { .. }) {
            if let Some(pid) = self.pid() {
                if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                    self.last_cwd = Some(path);
                }
            }
            if let Some(child) = self.child.as_mut() {
                if let Some(status) = child.try_wait() {
                    self.state = ProcessState::Exited(status);
                }
            }
        }
        self.state.clone()
    }

    /// The directory is read from the real process, not from a displayed label.
    pub fn current_directory(&mut self) -> Option<PathBuf> {
        if let Some(pid) = self.pid() {
            if let Ok(path) = std::fs::read_link(format!("/proc/{pid}/cwd")) {
                self.last_cwd = Some(path.clone());
                return Some(path);
            }
        }
        self.last_cwd
            .clone()
            .or_else(|| {
                self.verified_directory
                    .as_ref()
                    .map(|facts| facts.path.clone())
            })
            .or_else(|| self.initial_cwd.clone())
    }

    pub fn verified_directory(&self) -> Option<&DirectoryFacts> {
        self.verified_directory.as_ref()
    }

    pub fn size(&self) -> (u16, u16) {
        self.child
            .as_ref()
            .map(PtyChild::size)
            .unwrap_or((pty::DEFAULT_ROWS, pty::DEFAULT_COLS))
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> Result<(), TerminalError> {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if let Some(child) = self.child.as_mut() {
            child.resize(rows, cols)?;
        }
        lock_screen(&self.screen).resize(rows as usize, cols as usize);
        Ok(())
    }

    pub fn write_input(&mut self, bytes: &[u8]) -> Result<(), TerminalError> {
        if !self.is_running() {
            return Err(TerminalError::TabNotRunning(self.id));
        }
        let Some(child) = self.child.as_ref() else {
            return Err(TerminalError::TabNotRunning(self.id));
        };
        child.write_input(bytes)?;
        Ok(())
    }

    pub fn preedit(&self) -> &str {
        self.input.preedit()
    }

    pub fn set_preedit(&mut self, text: &str) {
        self.input.set_preedit(text);
    }

    pub fn clear_preedit(&mut self) {
        self.input.clear_preedit();
    }

    /// Only committed text is written to the child; any pre-edit is discarded.
    pub fn commit_text(&mut self, text: &str) -> Result<(), TerminalError> {
        self.input.clear_preedit();
        self.write_input(text.as_bytes())
    }

    pub fn input_context(&self) -> &InputContext {
        &self.input
    }

    pub fn input_context_mut(&mut self) -> &mut InputContext {
        &mut self.input
    }

    pub fn bracketed_paste(&self) -> bool {
        lock_screen(&self.screen).bracketed_paste()
    }

    pub(crate) fn paste_bytes(&mut self, text: &str) -> Result<(), TerminalError> {
        if self.bracketed_paste() {
            self.write_input(wrap_bracketed_paste(text).as_bytes())
        } else {
            self.write_input(text.as_bytes())
        }
    }

    pub fn screen_snapshot(&self) -> ScreenSnapshot {
        lock_screen(&self.screen).snapshot()
    }

    pub fn visible_lines(&self) -> Vec<String> {
        lock_screen(&self.screen).visible_lines()
    }

    pub fn scrollback_lines(&self) -> Vec<String> {
        lock_screen(&self.screen).scrollback_lines()
    }

    pub fn scrollback_len(&self) -> usize {
        lock_screen(&self.screen).scrollback_len()
    }

    pub fn take_events(&self) -> Vec<TerminalEvent> {
        lock_screen(&self.screen).take_events()
    }

    pub fn eof(&self) -> bool {
        self.child.as_ref().is_some_and(PtyChild::eof)
    }

    pub fn close_confirmed(&mut self) -> CloseSummary {
        let summary = match self.child.as_mut() {
            Some(child) => child.close_confirmed(),
            None => CloseSummary {
                pid: None,
                signaled: false,
                reaped: true,
                exit: None,
            },
        };
        if let Some(exit) = summary.exit.clone() {
            self.state = ProcessState::Exited(exit);
        }
        summary
    }
}

fn lock_screen(screen: &Mutex<TerminalScreen>) -> std::sync::MutexGuard<'_, TerminalScreen> {
    match screen.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}
