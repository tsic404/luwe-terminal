use std::path::PathBuf;

use crate::error::{HandoffError, TerminalError};
use crate::ids::{LoginId, PreviewId, TabId, WindowId};
use crate::input::{classify_paste, PasteKind, PastePreview};
use crate::pty::{self, CloseSummary, ShellCommand, VerifiedDirectory, WorkingDirectory};
use crate::tab::{ProcessSummary, Tab};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseDecision {
    Closed {
        summary: CloseSummary,
        remaining_tabs: usize,
    },
    NeedsConfirmation {
        tab_id: TabId,
        title: String,
        cwd: Option<PathBuf>,
        process: ProcessSummary,
    },
    TabNotFound(TabId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteCancelReason {
    NoActiveTab,
    TargetNotRunning,
    TargetChanged,
    PreviewGone,
    UserCancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PasteOutcome {
    Pasted {
        tab_id: TabId,
    },
    NeedsConfirmation(PastePreview),
    Cancelled {
        tab_id: Option<TabId>,
        reason: PasteCancelReason,
    },
}

/// One terminal window. It belongs to the login that started it, and the
/// login lifecycle is owned outside this type: closing the last tab never
/// logs out the graphical session.
pub struct TerminalWindow {
    id: WindowId,
    login: LoginId,
    shell: ShellCommand,
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_tab_id: u64,
    next_preview_id: u64,
    rows: u16,
    cols: u16,
}

impl TerminalWindow {
    pub fn new(id: WindowId, login: LoginId, shell: ShellCommand) -> Self {
        Self {
            id,
            login,
            shell,
            tabs: Vec::new(),
            active: None,
            next_tab_id: 1,
            next_preview_id: 1,
            rows: pty::DEFAULT_ROWS,
            cols: pty::DEFAULT_COLS,
        }
    }

    pub fn id(&self) -> WindowId {
        self.id
    }

    pub fn login(&self) -> &LoginId {
        &self.login
    }

    pub fn shell(&self) -> &ShellCommand {
        &self.shell
    }

    pub fn set_shell(&mut self, shell: ShellCommand) {
        self.shell = shell;
    }

    pub fn default_size(&self) -> (u16, u16) {
        (self.rows, self.cols)
    }

    pub fn set_default_size(&mut self, rows: u16, cols: u16) {
        self.rows = rows.max(1);
        self.cols = cols.max(1);
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_tab(&self) -> Option<TabId> {
        self.active
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id() == id)
    }

    pub fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id() == id)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        let active = self.active?;
        self.tab_mut(active)
    }

    /// Launcher entry: open a shell tab in the inherited or requested directory.
    pub fn open_shell_tab(&mut self, cwd: Option<PathBuf>) -> TabId {
        let working_directory = match cwd {
            Some(path) => WorkingDirectory::Path(path),
            None => WorkingDirectory::Inherit,
        };
        self.open_tab(
            self.shell.clone(),
            working_directory,
            "Terminal".to_string(),
        )
    }

    /// Files handoff entry: only a verified directory may start a child, and a
    /// failed start publishes no tab.
    pub fn open_verified_tab(
        &mut self,
        verified: VerifiedDirectory,
        title: String,
    ) -> Result<(TabId, u32), HandoffError> {
        let id = TabId(self.next_tab_id);
        match Tab::spawn(
            id,
            title,
            self.shell.clone(),
            WorkingDirectory::Verified(verified),
            self.rows,
            self.cols,
        ) {
            Ok(tab) => {
                let Some(pid) = tab.pid() else {
                    return Err(HandoffError::TerminalStartFailed {
                        detail: "the child process has no running pid".to_string(),
                    });
                };
                self.next_tab_id += 1;
                self.insert_tab(tab);
                Ok((id, pid))
            }
            Err((error, _, _)) => Err(match error {
                TerminalError::Pty(pty_error) => HandoffError::from(pty_error),
                other => HandoffError::TerminalStartFailed {
                    detail: other.to_string(),
                },
            }),
        }
    }

    fn open_tab(
        &mut self,
        command: ShellCommand,
        working_directory: WorkingDirectory,
        title: String,
    ) -> TabId {
        let id = TabId(self.next_tab_id);
        self.next_tab_id += 1;
        let tab = match Tab::spawn(
            id,
            title.clone(),
            command,
            working_directory,
            self.rows,
            self.cols,
        ) {
            Ok(tab) => tab,
            Err((error, rows, cols)) => Tab::failed(id, title, error.to_string(), rows, cols),
        };
        self.insert_tab(tab);
        id
    }

    fn insert_tab(&mut self, tab: Tab) {
        let id = tab.id();
        self.tabs.push(tab);
        self.activate(id);
    }

    fn activate(&mut self, tab_id: TabId) {
        if self.active == Some(tab_id) {
            return;
        }
        if let Some(previous) = self.active.and_then(|id| self.tab_mut(id)) {
            previous.clear_preedit();
            previous.input_context_mut().cancel_all_previews();
        }
        self.active = Some(tab_id);
    }

    pub fn switch_tab(&mut self, tab_id: TabId) -> Result<(), TerminalError> {
        if self.tab(tab_id).is_none() {
            return Err(TerminalError::TabNotFound(tab_id));
        }
        self.activate(tab_id);
        Ok(())
    }

    pub fn set_active_preedit(&mut self, text: &str) -> Result<(), TerminalError> {
        let active = self
            .active
            .ok_or(TerminalError::InvalidArgument("no active tab"))?;
        let tab = self
            .tab_mut(active)
            .ok_or(TerminalError::TabNotFound(active))?;
        tab.set_preedit(text);
        Ok(())
    }

    pub fn clear_active_preedit(&mut self) {
        if let Some(tab) = self.active_tab_mut() {
            tab.clear_preedit();
        }
    }

    pub fn commit_to_active(&mut self, text: &str) -> Result<(), TerminalError> {
        let active = self
            .active
            .ok_or(TerminalError::InvalidArgument("no active tab"))?;
        let tab = self
            .tab_mut(active)
            .ok_or(TerminalError::TabNotFound(active))?;
        tab.commit_text(text)
    }

    pub fn paste(&mut self, text: &str) -> PasteOutcome {
        let Some(active) = self.active else {
            return PasteOutcome::Cancelled {
                tab_id: None,
                reason: PasteCancelReason::NoActiveTab,
            };
        };
        let (title, cwd) = {
            let Some(tab) = self.tab_mut(active) else {
                return PasteOutcome::Cancelled {
                    tab_id: None,
                    reason: PasteCancelReason::NoActiveTab,
                };
            };
            if !tab.is_running() {
                return PasteOutcome::Cancelled {
                    tab_id: Some(active),
                    reason: PasteCancelReason::TargetNotRunning,
                };
            }
            if classify_paste(text) == PasteKind::Direct {
                return match tab.paste_bytes(text) {
                    Ok(()) => PasteOutcome::Pasted { tab_id: active },
                    Err(_) => PasteOutcome::Cancelled {
                        tab_id: Some(active),
                        reason: PasteCancelReason::TargetNotRunning,
                    },
                };
            }
            (tab.title(), tab.current_directory())
        };
        let preview_id = PreviewId(self.next_preview_id);
        self.next_preview_id += 1;
        let preview = PastePreview {
            id: preview_id,
            target_tab: active,
            target_title: title,
            target_cwd: cwd,
            text: text.to_string(),
        };
        if let Some(tab) = self.tab_mut(active) {
            tab.input_context_mut().add_preview(preview.clone());
        }
        PasteOutcome::NeedsConfirmation(preview)
    }

    pub fn confirm_paste(&mut self, preview_id: PreviewId) -> PasteOutcome {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.input_context().pending_preview(preview_id).is_some())
        else {
            return PasteOutcome::Cancelled {
                tab_id: None,
                reason: PasteCancelReason::PreviewGone,
            };
        };
        let Some(preview) = self.tabs[index]
            .input_context_mut()
            .take_preview(preview_id)
        else {
            return PasteOutcome::Cancelled {
                tab_id: None,
                reason: PasteCancelReason::PreviewGone,
            };
        };
        let target = preview.target_tab;
        if self.active != Some(target) {
            return PasteOutcome::Cancelled {
                tab_id: Some(target),
                reason: PasteCancelReason::TargetChanged,
            };
        }
        let Some(tab) = self.tab_mut(target) else {
            return PasteOutcome::Cancelled {
                tab_id: Some(target),
                reason: PasteCancelReason::TargetChanged,
            };
        };
        if !tab.is_running() {
            return PasteOutcome::Cancelled {
                tab_id: Some(target),
                reason: PasteCancelReason::TargetNotRunning,
            };
        }
        match tab.paste_bytes(&preview.text) {
            Ok(()) => PasteOutcome::Pasted { tab_id: target },
            Err(_) => PasteOutcome::Cancelled {
                tab_id: Some(target),
                reason: PasteCancelReason::TargetNotRunning,
            },
        }
    }

    pub fn cancel_paste(&mut self, preview_id: PreviewId) -> PasteOutcome {
        let Some(index) = self
            .tabs
            .iter()
            .position(|tab| tab.input_context().pending_preview(preview_id).is_some())
        else {
            return PasteOutcome::Cancelled {
                tab_id: None,
                reason: PasteCancelReason::PreviewGone,
            };
        };
        let removed = self.tabs[index]
            .input_context_mut()
            .cancel_preview(preview_id);
        PasteOutcome::Cancelled {
            tab_id: removed.map(|preview| preview.target_tab),
            reason: PasteCancelReason::UserCancelled,
        }
    }

    pub fn pending_previews(&self) -> Vec<PastePreview> {
        self.tabs
            .iter()
            .flat_map(|tab| tab.input_context().pending_previews().iter().cloned())
            .collect()
    }

    pub fn request_close_tab(&mut self, tab_id: TabId) -> CloseDecision {
        let Some(index) = self.tabs.iter().position(|tab| tab.id() == tab_id) else {
            return CloseDecision::TabNotFound(tab_id);
        };
        if self.tabs[index].is_busy() {
            let title = self.tabs[index].title();
            let cwd = self.tabs[index].current_directory();
            let process = self.tabs[index].process_summary();
            return CloseDecision::NeedsConfirmation {
                tab_id,
                title,
                cwd,
                process,
            };
        }
        let summary = self.remove_tab(index);
        CloseDecision::Closed {
            summary,
            remaining_tabs: self.tabs.len(),
        }
    }

    pub fn confirm_close_tab(&mut self, tab_id: TabId) -> Result<CloseSummary, TerminalError> {
        let Some(index) = self.tabs.iter().position(|tab| tab.id() == tab_id) else {
            return Err(TerminalError::TabNotFound(tab_id));
        };
        Ok(self.remove_tab(index))
    }

    pub fn cancel_close_tab(&mut self, tab_id: TabId) -> Result<(), TerminalError> {
        if self.tab(tab_id).is_none() {
            return Err(TerminalError::TabNotFound(tab_id));
        }
        Ok(())
    }

    fn remove_tab(&mut self, index: usize) -> CloseSummary {
        let mut tab = self.tabs.remove(index);
        let summary = tab.close_confirmed();
        if self.active == Some(tab.id()) {
            self.active = self
                .tabs
                .last()
                .map(Tab::id)
                .or_else(|| self.tabs.first().map(Tab::id));
        }
        summary
    }

    pub fn resize_all(&mut self, rows: u16, cols: u16) -> Result<(), TerminalError> {
        self.set_default_size(rows, cols);
        for tab in &mut self.tabs {
            tab.resize(rows, cols)?;
        }
        Ok(())
    }
}
