//! Keep accepted project roots with the owning thread, including background session caches.

use super::*;
use codex_utils_absolute_path::AbsolutePathBuf;
use codex_utils_path_uri::PathUri;

impl App {
    pub(super) async fn record_project_roots(
        &mut self,
        thread_id: ThreadId,
        roots: &[AbsolutePathBuf],
        added: &[AbsolutePathBuf],
    ) {
        let session_roots: Vec<_> = roots.iter().map(PathUri::from_abs_path).collect();
        if self.active_thread_id == Some(thread_id) {
            self.chat_widget.on_projects_attached(&session_roots, added);
            if !self.app_server_target.uses_remote_workspace() {
                crate::session_state::sync_local_workspace_roots(&mut self.config, &session_roots);
            }
        }
        if self.primary_thread_id == Some(thread_id)
            && let Some(session) = self.primary_session_configured.as_mut()
        {
            session.runtime_workspace_roots.clone_from(&session_roots);
        }
        if let Some(blank) = self.agents_overview.blank_sessions.get_mut(&thread_id) {
            blank
                .session
                .runtime_workspace_roots
                .clone_from(&session_roots);
        }
        if let Some(channel) = self.thread_event_channels.get(&thread_id) {
            let mut store = channel.store.lock().await;
            if let Some(session) = store.session.as_mut() {
                session.runtime_workspace_roots = session_roots;
            }
        }
    }
}
