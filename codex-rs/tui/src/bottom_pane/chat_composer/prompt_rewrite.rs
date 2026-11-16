//! Atomic prompt-rewrite capture and application for the composer.

use super::super::textarea::VimPersistentState;
use super::ChatComposer;
use super::ComposerDraftSnapshot;
use super::ShellPrefixHandling;
use crate::prompt_rewrite::RewrittenComposerDraft;

impl ChatComposer {
    /// Flush any buffered paste before capturing the content guarded by a rewrite request.
    pub(crate) fn prepare_prompt_rewrite_snapshot(&mut self) -> ComposerDraftSnapshot {
        self.flush_pending_paste_burst();
        self.draft_snapshot()
    }

    pub(crate) fn recognizes_prompt_rewrite_excluded_slash_command(&self) -> bool {
        self.slash_input().recognizes_command(&self.current_text())
    }

    /// Apply a rewrite as one undoable edit if the content has not changed since capture.
    pub(crate) fn apply_prompt_rewrite(
        &mut self,
        expected: &ComposerDraftSnapshot,
        rewritten: RewrittenComposerDraft,
    ) -> bool {
        self.flush_pending_paste_burst();
        if !self.draft_snapshot().has_same_content(expected) {
            return false;
        }

        self.commit_edit();
        self.set_current_cursor(expected.cursor);
        self.begin_edit_transaction();
        let history = std::mem::take(&mut self.edit_history);
        let mut vim_state = VimPersistentState::default();
        self.draft
            .textarea
            .swap_vim_persistent_state(&mut vim_state);
        let local_image_paths = expected
            .local_images
            .iter()
            .map(|image| image.path.clone())
            .collect();
        self.set_remote_image_urls(expected.remote_image_urls.clone());
        self.set_text_content_with_shell_prefix(
            rewritten.text,
            rewritten.text_elements,
            local_image_paths,
            expected.mention_bindings.clone(),
            ShellPrefixHandling::Literal,
        );
        self.set_pending_pastes(expected.pending_pastes.clone());
        self.set_current_cursor(self.current_text().len());
        self.sync_popups();
        self.draft
            .textarea
            .swap_vim_persistent_state(&mut vim_state);
        self.edit_history = history;
        self.commit_edit();
        true
    }
}
