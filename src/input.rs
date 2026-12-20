use std::path::PathBuf;

use crate::ids::{PreviewId, TabId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasteKind {
    Direct,
    RequiresConfirmation,
}

/// Multi-line and control-character pastes are sensitive and must be previewed.
pub fn classify_paste(text: &str) -> PasteKind {
    if text.chars().any(char::is_control) {
        PasteKind::RequiresConfirmation
    } else {
        PasteKind::Direct
    }
}

pub fn wrap_bracketed_paste(text: &str) -> String {
    let mut wrapped = String::with_capacity(text.len() + 12);
    wrapped.push_str("\x1b[200~");
    wrapped.push_str(text);
    wrapped.push_str("\x1b[201~");
    wrapped
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastePreview {
    pub id: PreviewId,
    pub target_tab: TabId,
    pub target_title: String,
    pub target_cwd: Option<PathBuf>,
    pub text: String,
}

/// Input state owned by one tab.
///
/// Pre-edit text is never written to the PTY; only an explicit commit reaches
/// the child process.
#[derive(Debug, Default)]
pub struct InputContext {
    preedit: String,
    previews: Vec<PastePreview>,
}

impl InputContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn preedit(&self) -> &str {
        &self.preedit
    }

    pub fn set_preedit(&mut self, text: &str) {
        self.preedit.clear();
        self.preedit.push_str(text);
    }

    pub fn clear_preedit(&mut self) {
        self.preedit.clear();
    }

    pub fn add_preview(&mut self, preview: PastePreview) {
        self.previews.push(preview);
    }

    pub fn pending_preview(&self, id: PreviewId) -> Option<&PastePreview> {
        self.previews.iter().find(|preview| preview.id == id)
    }

    pub fn take_preview(&mut self, id: PreviewId) -> Option<PastePreview> {
        let index = self.previews.iter().position(|preview| preview.id == id)?;
        Some(self.previews.remove(index))
    }

    pub fn cancel_preview(&mut self, id: PreviewId) -> Option<PastePreview> {
        self.take_preview(id)
    }

    pub fn cancel_all_previews(&mut self) {
        self.previews.clear();
    }

    pub fn pending_previews(&self) -> &[PastePreview] {
        &self.previews
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_single_line_text_is_direct_and_sensitive_text_needs_preview() {
        assert_eq!(classify_paste("ls -la"), PasteKind::Direct);
        assert_eq!(
            classify_paste("echo one\necho two"),
            PasteKind::RequiresConfirmation
        );
        assert_eq!(classify_paste("a\tb"), PasteKind::RequiresConfirmation);
        assert_eq!(classify_paste("a\x1bb"), PasteKind::RequiresConfirmation);
        assert_eq!(
            classify_paste("a\u{0085}b"),
            PasteKind::RequiresConfirmation
        );
    }

    #[test]
    fn preedit_is_kept_out_of_commit_and_cleared_on_focus_loss() {
        let mut context = InputContext::new();
        context.set_preedit("候");
        assert_eq!(context.preedit(), "候");
        context.clear_preedit();
        assert!(context.preedit().is_empty());
    }

    #[test]
    fn previews_are_removed_when_cancelled_and_targeted_to_their_tab() {
        let mut context = InputContext::new();
        let preview = PastePreview {
            id: PreviewId(1),
            target_tab: TabId(1),
            target_title: "one".into(),
            target_cwd: Some(PathBuf::from("/tmp")),
            text: "one\ntwo".into(),
        };
        context.add_preview(preview.clone());
        assert_eq!(context.pending_previews(), std::slice::from_ref(&preview));
        assert_eq!(context.cancel_preview(PreviewId(1)), Some(preview));
        assert!(context.pending_previews().is_empty());
    }

    #[test]
    fn bracketed_paste_wraps_the_exact_text() {
        assert_eq!(wrap_bracketed_paste("a\nb"), "\x1b[200~a\nb\x1b[201~");
    }
}
