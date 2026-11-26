//! Archive the current chat before opening a fresh chat or exiting the TUI.

use super::session_lifecycle::FreshSessionStart;
use super::*;
use crate::app_event::ArchiveMode;

impl App {
    pub(super) async fn archive_current_thread(
        &mut self,
        tui: &mut tui::Tui,
        app_server: &mut AppServerSession,
        mode: ArchiveMode,
    ) -> Result<AppRunControl> {
        let Some(thread_id) = self.active_thread_id.or(self.chat_widget.thread_id()) else {
            self.chat_widget
                .add_error_message("A thread must start before it can be archived.".to_string());
            return Ok(AppRunControl::Continue);
        };
        if self.side_threads.contains_key(&thread_id) {
            self.chat_widget.add_error_message(
                "'/archive' is unavailable in side conversations. Press Ctrl+C to return to the main thread first."
                    .to_string(),
            );
            return Ok(AppRunControl::Continue);
        }

        let show_progress = !self.side_threads.is_empty() && {
            let subtree = self.known_thread_subtree(thread_id);
            self.side_threads
                .values()
                .any(|side| subtree.contains(&side.parent_thread_id))
        };
        if show_progress {
            self.chat_widget
                .set_footer_hint_override(Some(vec![("Archiving…".into(), String::new())]));
            // Cleanup waits outside the event loop. Paint before sending its first request.
            if let Err(error) = (|| -> Result<_> {
                let screen_size = tui.prepare_draw_size()?;
                self.handle_draw_pre_render(tui, screen_size)?;
                self.render_chat_widget_frame(tui, screen_size)
            })() {
                tracing::warn!(%error, "failed to render archive progress");
            }
        }
        let cleaned_up = self
            .shutdown_side_threads(app_server, Some(thread_id))
            .await;
        if show_progress {
            self.chat_widget.set_footer_hint_override(/*items*/ None);
        }
        if !cleaned_up {
            return Ok(AppRunControl::Continue);
        }

        let result = async {
            self.stop_voice_for_removed_thread(app_server, thread_id)
                .await?;
            app_server.thread_archive(thread_id).await
        }
        .await;
        Ok(match result {
            Ok(()) => {
                // The server closed the archived task and canceled its outstanding requests.
                let source = thread_id.to_string();
                for (_, (_, task)) in self
                    .dynamic_tool_tasks
                    .extract_if(|_, (thread, _)| *thread == source)
                {
                    task.abort();
                }
                self.track_agents_overview_notification(&ServerNotification::ThreadArchived(
                    codex_app_server_protocol::ThreadArchivedNotification { thread_id: source },
                ));
                self.discard_thread_local_state(thread_id).await;
                self.agents_overview.input_states.remove(&thread_id);
                self.agents_overview.dispatched_requests.remove(&thread_id);
                match mode {
                    ArchiveMode::NewChat => {
                        self.start_fresh_session(
                            tui,
                            app_server,
                            FreshSessionStart::PreserveCurrentView(None),
                            /*initial_user_message*/ None,
                            /*new_thread_name*/ None,
                        )
                        .await;
                        self.chat_widget.add_info_message(
                            "Archived previous chat.".to_string(),
                            /*hint*/ None,
                        );
                        tui.frame_requester().schedule_frame();
                        AppRunControl::Continue
                    }
                    ArchiveMode::Exit => AppRunControl::Exit(ExitReason::Archived(thread_id)),
                }
            }
            Err(err) => {
                self.chat_widget
                    .add_error_message(format!("Failed to archive current thread: {err}"));
                AppRunControl::Continue
            }
        })
    }
}
