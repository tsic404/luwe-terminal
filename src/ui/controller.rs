use std::collections::VecDeque;
use std::path::PathBuf;

use crate::error::TerminalError;
use crate::ids::TabId;
use crate::input::PastePreview;
use crate::preferences::Preferences;
use crate::screen::{ScreenSnapshot, TerminalEvent};
use crate::tab::ProcessSummary;
use crate::window::{CloseDecision, PasteCancelReason, PasteOutcome, TerminalWindow};

use super::copy;
use super::render::preview_display;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabView {
    pub id: TabId,
    pub title: String,
    pub cwd: Option<PathBuf>,
    pub process: ProcessSummary,
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteDialog {
    pub preview: PastePreview,
    pub preview_display: String,
    pub escaped_controls: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloseDialog {
    pub tab_id: TabId,
    pub title: String,
    pub cwd: Option<PathBuf>,
    pub process: ProcessSummary,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    Paste(PasteDialog),
    Close(CloseDialog),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    ClipboardBlocked,
    Hyperlink { uri: String },
    Status(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiEffect {
    FocusTerminal,
    DialogChanged,
    NoticeChanged,
    ChromeChanged,
}

/// Identifies the input-method context bound to the active tab. A session is
/// invalidated whenever focus or the active tab changes, so signals from an
/// abandoned composition cannot reach any tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImeSession {
    tab: TabId,
    generation: u64,
}

/// Owns the interaction state that the GTK widgets present. Keeping the state
/// transitions here lets the acceptance scenarios run without a display.
pub struct UiController {
    window: TerminalWindow,
    preferences: Preferences,
    dialog: Option<Dialog>,
    notice: Option<Notice>,
    effects: VecDeque<UiEffect>,
    last_resize: Option<(TabId, u16, u16)>,
    ime_generation: u64,
    ime_owner: Option<TabId>,
}

impl UiController {
    pub fn new(window: TerminalWindow) -> Self {
        Self {
            window,
            preferences: Preferences::default(),
            dialog: None,
            notice: None,
            effects: VecDeque::new(),
            last_resize: None,
            ime_generation: 0,
            ime_owner: None,
        }
    }

    pub fn launch(window: TerminalWindow, initial_dir: Option<PathBuf>) -> Self {
        let mut controller = Self::new(window);
        controller.open_shell_tab(initial_dir);
        controller
    }

    pub fn window(&self) -> &TerminalWindow {
        &self.window
    }

    pub fn window_mut(&mut self) -> &mut TerminalWindow {
        &mut self.window
    }

    pub fn preferences(&self) -> &Preferences {
        &self.preferences
    }

    pub fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    pub fn notice(&self) -> Option<&Notice> {
        self.notice.as_ref()
    }

    pub fn take_effects(&mut self) -> Vec<UiEffect> {
        self.effects.drain(..).collect()
    }

    pub fn dismiss_notice(&mut self) {
        if self.notice.take().is_some() {
            self.effects.push_back(UiEffect::NoticeChanged);
        }
    }

    pub fn note_status(&mut self, message: &str) {
        self.set_notice(Notice::Status(message.to_string()));
    }

    pub fn active_snapshot(&self) -> Option<ScreenSnapshot> {
        self.window
            .active_tab()
            .and_then(|id| self.window.tab(id))
            .map(|tab| tab.screen_snapshot())
    }

    pub fn active_preedit(&self) -> String {
        self.window
            .active_tab()
            .and_then(|id| self.window.tab(id))
            .map(|tab| tab.preedit().to_string())
            .unwrap_or_default()
    }

    pub fn ime_session(&self) -> Option<ImeSession> {
        if self.dialog.is_some() {
            return None;
        }
        let tab = self.window.active_tab()?;
        Some(ImeSession {
            tab,
            generation: self.ime_generation,
        })
    }

    pub fn tab_views(&mut self) -> Vec<TabView> {
        let active = self.window.active_tab();
        let ids: Vec<TabId> = self.window.tabs().iter().map(|tab| tab.id()).collect();
        let mut views = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(tab) = self.window.tab_mut(id) else {
                continue;
            };
            let process = tab.process_summary();
            let cwd = tab.current_directory();
            let title = tab.title();
            views.push(TabView {
                id,
                title,
                cwd,
                process,
                active: active == Some(id),
            });
        }
        views
    }

    pub fn open_shell_tab(&mut self, cwd: Option<PathBuf>) -> TabId {
        self.abandon_ime();
        self.clear_status_notice();
        self.cancel_paste_for_target_loss(copy::PASTE_TARGET_CHANGED);
        let id = self.window.open_shell_tab(cwd);
        self.effects.push_back(UiEffect::ChromeChanged);
        self.effects.push_back(UiEffect::FocusTerminal);
        id
    }

    pub fn switch_tab(&mut self, tab_id: TabId) -> Result<(), TerminalError> {
        if self.window.tab(tab_id).is_none() {
            return Err(TerminalError::TabNotFound(tab_id));
        }
        self.abandon_ime();
        self.clear_status_notice();
        self.cancel_paste_for_target_loss(copy::PASTE_TARGET_CHANGED);
        self.window.switch_tab(tab_id)?;
        self.effects.push_back(UiEffect::ChromeChanged);
        self.effects.push_back(UiEffect::FocusTerminal);
        Ok(())
    }

    pub fn cycle_tab(&mut self, forward: bool) -> bool {
        let ids: Vec<TabId> = self.window.tabs().iter().map(|tab| tab.id()).collect();
        if ids.is_empty() {
            return false;
        }
        let current = self
            .window
            .active_tab()
            .and_then(|id| ids.iter().position(|candidate| *candidate == id))
            .unwrap_or(0);
        let next = if forward {
            (current + 1) % ids.len()
        } else {
            (current + ids.len() - 1) % ids.len()
        };
        self.switch_tab(ids[next]).is_ok()
    }

    pub fn request_close_active(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        if let Some(tab_id) = self.window.active_tab() {
            self.request_close_tab(tab_id);
        }
    }

    pub fn request_close_tab(&mut self, tab_id: TabId) {
        self.abandon_ime();
        let title = self.window.tab(tab_id).map(|tab| tab.title());
        match self.window.request_close_tab(tab_id) {
            CloseDecision::Closed { .. } => {
                if let Some(title) = title {
                    self.set_notice(Notice::Status(copy::closed_notice(&title)));
                }
                self.effects.push_back(UiEffect::DialogChanged);
                self.effects.push_back(UiEffect::ChromeChanged);
                self.effects.push_back(UiEffect::FocusTerminal);
            }
            CloseDecision::NeedsConfirmation {
                tab_id,
                title,
                cwd,
                process,
            } => {
                self.clear_status_notice();
                self.dialog = Some(Dialog::Close(CloseDialog {
                    tab_id,
                    title,
                    cwd,
                    process,
                }));
                self.effects.push_back(UiEffect::DialogChanged);
            }
            CloseDecision::TabNotFound(_) => {
                self.set_notice(Notice::Status(copy::CLOSE_TAB_MISSING.to_string()));
            }
        }
    }

    pub fn paste_text(&mut self, text: &str) -> PasteOutcome {
        if self.dialog.is_some() {
            return PasteOutcome::Cancelled {
                tab_id: self.window.active_tab(),
                reason: PasteCancelReason::TargetChanged,
            };
        }
        let outcome = self.window.paste(text);
        match &outcome {
            PasteOutcome::Pasted { .. } => {
                self.set_notice(Notice::Status(copy::PASTE_PASTED.to_string()));
                self.effects.push_back(UiEffect::ChromeChanged);
            }
            PasteOutcome::NeedsConfirmation(preview) => {
                let display = preview_display(&preview.text);
                self.abandon_ime();
                self.clear_status_notice();
                self.dialog = Some(Dialog::Paste(PasteDialog {
                    preview: preview.clone(),
                    preview_display: display.text,
                    escaped_controls: display.escaped_controls,
                }));
                self.effects.push_back(UiEffect::DialogChanged);
            }
            PasteOutcome::Cancelled { reason, .. } => {
                self.set_notice(Notice::Status(
                    copy::paste_cancel_reason(*reason).to_string(),
                ));
                self.effects.push_back(UiEffect::ChromeChanged);
            }
        }
        outcome
    }

    pub fn confirm_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.abandon_ime();
        match dialog {
            Dialog::Paste(dialog) => match self.window.confirm_paste(dialog.preview.id) {
                PasteOutcome::Pasted { .. } => {
                    self.set_notice(Notice::Status(copy::PASTE_PASTED.to_string()));
                }
                PasteOutcome::Cancelled { reason, .. } => {
                    self.set_notice(Notice::Status(
                        copy::paste_cancel_reason(reason).to_string(),
                    ));
                }
                PasteOutcome::NeedsConfirmation(_) => {}
            },
            Dialog::Close(dialog) => match self.window.confirm_close_tab(dialog.tab_id) {
                Ok(_) => self.set_notice(Notice::Status(copy::closed_notice(&dialog.title))),
                Err(_) => self.set_notice(Notice::Status(copy::CLOSE_TAB_MISSING.to_string())),
            },
        }
        self.effects.push_back(UiEffect::DialogChanged);
        self.effects.push_back(UiEffect::ChromeChanged);
        self.effects.push_back(UiEffect::FocusTerminal);
    }

    pub fn cancel_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        self.abandon_ime();
        match dialog {
            Dialog::Paste(dialog) => {
                let _ = self.window.cancel_paste(dialog.preview.id);
                self.set_notice(Notice::Status(copy::PASTE_CANCELLED.to_string()));
            }
            Dialog::Close(dialog) => {
                let _ = self.window.cancel_close_tab(dialog.tab_id);
                self.set_notice(Notice::Status(copy::CLOSE_CANCELLED.to_string()));
            }
        }
        self.effects.push_back(UiEffect::DialogChanged);
        self.effects.push_back(UiEffect::ChromeChanged);
        self.effects.push_back(UiEffect::FocusTerminal);
    }

    /// Drops any live composition and invalidates input signals from the
    /// previous focus or tab.
    pub fn abandon_ime(&mut self) {
        if let Some(owner) = self.ime_owner.take() {
            if let Some(tab) = self.window.tab_mut(owner) {
                tab.clear_preedit();
            }
        }
        if let Some(active) = self.window.active_tab() {
            if let Some(tab) = self.window.tab_mut(active) {
                tab.clear_preedit();
            }
        }
        self.ime_generation = self.ime_generation.wrapping_add(1);
    }

    pub fn ime_preedit(&mut self, session: ImeSession, text: &str) {
        if self.dialog.is_some() || self.ime_session() != Some(session) {
            return;
        }
        if text.is_empty() {
            if let Some(owner) = self.ime_owner.take() {
                if let Some(tab) = self.window.tab_mut(owner) {
                    tab.clear_preedit();
                }
            }
            if let Some(tab) = self.window.tab_mut(session.tab) {
                tab.clear_preedit();
            }
            return;
        }
        match self.ime_owner {
            Some(owner) if owner != session.tab => return,
            None => self.ime_owner = Some(session.tab),
            Some(_) => {}
        }
        let _ = self.window.set_active_preedit(text);
    }

    pub fn ime_commit(&mut self, session: ImeSession, text: &str) {
        if self.dialog.is_some() || self.ime_session() != Some(session) {
            return;
        }
        if let Some(owner) = self.ime_owner.take() {
            if let Some(tab) = self.window.tab_mut(owner) {
                tab.clear_preedit();
            }
            if owner != session.tab {
                return;
            }
        }
        let _ = self.window.commit_to_active(text);
        self.effects.push_back(UiEffect::ChromeChanged);
    }

    pub fn set_preedit(&mut self, text: &str) {
        if let Some(session) = self.ime_session() {
            self.ime_preedit(session, text);
        }
    }

    pub fn clear_preedit(&mut self) {
        if let Some(owner) = self.ime_owner.take() {
            if let Some(tab) = self.window.tab_mut(owner) {
                tab.clear_preedit();
            }
        }
        self.window.clear_active_preedit();
    }

    pub fn commit_text(&mut self, text: &str) {
        if let Some(session) = self.ime_session() {
            self.ime_commit(session, text);
        }
    }

    pub fn focus_lost(&mut self) {
        self.abandon_ime();
    }

    pub fn send_input(&mut self, bytes: &[u8]) {
        if self.dialog.is_some() {
            return;
        }
        if let Some(tab) = self.window.active_tab_mut() {
            let _ = tab.write_input(bytes);
        }
    }

    /// A size change belongs to the visible tab; hidden tabs keep their PTY
    /// dimensions until they are shown.
    pub fn resize_active(&mut self, rows: u16, cols: u16) {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let Some(active) = self.window.active_tab() else {
            return;
        };
        if self.last_resize == Some((active, rows, cols)) {
            return;
        }
        if let Some(tab) = self.window.tab_mut(active) {
            let _ = tab.resize(rows, cols);
        }
        self.last_resize = Some((active, rows, cols));
    }

    pub fn poll(&mut self) {
        let ids: Vec<TabId> = self.window.tabs().iter().map(|tab| tab.id()).collect();
        for id in ids {
            let Some(tab) = self.window.tab_mut(id) else {
                continue;
            };
            for event in tab.take_events() {
                match event {
                    TerminalEvent::Hyperlink { uri } => {
                        self.set_notice(Notice::Hyperlink { uri });
                    }
                    TerminalEvent::ClipboardRequestBlocked => {
                        self.set_notice(Notice::ClipboardBlocked);
                    }
                    TerminalEvent::Bell | TerminalEvent::TitleChanged(_) => {}
                }
            }
        }

        let paste_target = match &self.dialog {
            Some(Dialog::Paste(dialog)) => Some(dialog.preview.target_tab),
            _ => None,
        };
        if let Some(target) = paste_target {
            if self.window.active_tab() != Some(target) {
                self.cancel_paste_for_target_loss(copy::PASTE_TARGET_CHANGED);
            } else {
                let running = self
                    .window
                    .tab_mut(target)
                    .is_some_and(|tab| tab.is_running());
                if !running {
                    self.cancel_paste_for_target_loss(copy::PASTE_TARGET_EXITED);
                }
            }
        }

        let close_target = match &self.dialog {
            Some(Dialog::Close(dialog)) => Some(dialog.tab_id),
            _ => None,
        };
        if let Some(target) = close_target {
            if self.window.tab(target).is_none() {
                self.dialog = None;
                self.set_notice(Notice::Status(copy::CLOSE_TAB_MISSING.to_string()));
                self.effects.push_back(UiEffect::DialogChanged);
            }
        }
    }

    fn cancel_paste_for_target_loss(&mut self, message: &'static str) {
        if let Some(Dialog::Paste(dialog)) = self.dialog.take() {
            let _ = self.window.cancel_paste(dialog.preview.id);
            self.set_notice(Notice::Status(message.to_string()));
            self.effects.push_back(UiEffect::DialogChanged);
        }
    }

    fn set_notice(&mut self, notice: Notice) {
        self.notice = Some(notice);
        self.effects.push_back(UiEffect::NoticeChanged);
    }

    fn clear_status_notice(&mut self) {
        if matches!(self.notice, Some(Notice::Status(_))) {
            self.notice = None;
            self.effects.push_back(UiEffect::NoticeChanged);
        }
    }
}
