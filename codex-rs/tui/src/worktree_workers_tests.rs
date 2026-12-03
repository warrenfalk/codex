use super::*;
use crate::app_event::AppEvent;
use crate::legacy_core::config::ConfigBuilder;
use crate::legacy_core::config::ConfigOverrides;
use crate::test_support::boxed_future;
use codex_app_server_client::AppServerEvent;
use codex_app_server_protocol::DynamicToolCallOutputContentItem;
use codex_app_server_protocol::ServerNotification;
use codex_app_server_protocol::ThreadResumeParams;
use codex_app_server_protocol::ThreadResumeResponse;
use codex_config::LoaderOverrides;
use std::fs;
use std::os::unix::fs::PermissionsExt;

fn git(root: &Path, args: &[&str]) -> color_eyre::Result<()> {
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args([
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgSign=false",
        ])
        .args(args)
        .output()?;
    color_eyre::eyre::ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}

#[tokio::test]
async fn worktree_worker_runs_in_provisioned_checkout_and_reuses_the_thread()
-> color_eyre::Result<()> {
    boxed_future!(worker_scenario()).await
}

async fn worker_scenario() -> color_eyre::Result<()> {
    let home = tempfile::tempdir()?;
    let base = dunce::canonicalize(home.path())?;
    let repo = base.join("project");
    let workers = base.join("workers");
    fs::create_dir(&repo)?;
    fs::create_dir(&workers)?;
    git(&repo, &["init", "--initial-branch=main"])?;
    git(&repo, &["commit", "--allow-empty", "-m", "base"])?;
    let script = base.join("mk-fork");
    fs::write(
        &script,
        r#"#!/bin/sh
set -eu
if [ "$1" = outside ]; then
    printf '%s\n' "$PWD"
    exit
fi
checkout="$PWD/../workers/$1"
if [ ! -d "$checkout" ]; then
    git worktree add -b "$2" "$checkout" >&2
fi
printf '%s\n' "$checkout"
"#,
    )?;
    fs::set_permissions(&script, fs::Permissions::from_mode(/*mode*/ 0o755))?;
    fs::write(
        base.join(CONFIG_FILE),
        format!(
            "[projects.{repo:?}]\nprovisioner = {script:?}\nworktree_root = {workers:?}\naccepts_branch = true\nworker_permissions = 'isolated-worker'\n"
        ),
    )?;
    let responses =
        app_test_support::create_mock_responses_server_repeating_assistant("Done").await;
    app_test_support::MockResponsesConfig::new(&responses.uri()).write(&base)?;
    let config_path = base.join("config.toml");
    let config_text = fs::read_to_string(&config_path)?;
    fs::write(
        config_path,
        format!(
            "{config_text}\n[permissions.isolated-worker.filesystem]\n':root' = 'read'\n':workspace_roots' = 'write'\n"
        ),
    )?;
    let config = ConfigBuilder::default()
        .codex_home(base.clone())
        .harness_overrides(ConfigOverrides {
            cwd: Some(repo.clone()),
            ..Default::default()
        })
        .loader_overrides(LoaderOverrides::without_managed_config_for_tests())
        .build()
        .await?;
    let mut server = Box::pin(crate::start_embedded_app_server_for_picker(&config)).await?;
    let source = Box::pin(server.start_thread(&config)).await?;
    let source_id = source.session.thread_id.to_string();
    let (events, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    let events = AppEventSender::new(events);
    let features = config.features.get();
    let handle = server.request_handle();
    let call = |name: &str, branch: &str| DynamicToolCallParams {
        thread_id: source_id.clone(),
        turn_id: "test-turn".to_owned(),
        call_id: "test-call".to_owned(),
        namespace: Some(super::super::NAMESPACE.to_owned()),
        tool: TOOL_NAME.to_owned(),
        arguments: json!({"name": name, "branch": branch, "prompt": "Inspect the checkout"}),
    };
    let rejected = execute(
        &handle,
        call("outside", "feature/outside"),
        &base,
        features,
        &events,
    )
    .await;
    assert!(!rejected.success, "{rejected:?}");
    assert!(format!("{rejected:?}").contains("outside the configured worktree root"));
    let registered = tokio::spawn(async move {
        let Some(AppEvent::DynamicToolThreadStarted {
            thread, registered, ..
        }) = receiver.recv().await
        else {
            panic!("expected worker registration");
        };
        registered
            .send(())
            .expect("acknowledge background registration");
        thread
    });
    let response = tokio::time::timeout(
        Duration::from_secs(20),
        execute(
            &handle,
            call("task", "feature/task"),
            &base,
            features,
            &events,
        ),
    )
    .await?;
    let response = response_value(response)?;
    assert_eq!(response["state"], "started", "{response}");
    assert_eq!(response["branch"], "feature/task");
    let thread_id = response["threadId"].as_str().expect("thread ID");
    let worker_path = workers.join("task");
    assert_eq!(registered.await?.cwd.as_path(), worker_path);
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(event) = server.next_event().await {
            if let AppServerEvent::ServerNotification(notification) = event.event
                && let ServerNotification::TurnCompleted(completed) = notification.as_ref()
                && completed.thread_id == thread_id
            {
                return;
            }
        }
        panic!("worker turn did not complete");
    })
    .await?;
    let resumed: ThreadResumeResponse = handle
        .request_typed(ClientRequest::ThreadResume {
            request_id: request_id(),
            params: ThreadResumeParams {
                thread_id: thread_id.to_owned(),
                ..Default::default()
            },
        })
        .await?;
    assert_eq!(resumed.cwd.as_path(), worker_path);
    assert_eq!(
        resumed.runtime_workspace_roots,
        vec![LegacyAppPathString::from_string(
            worker_path.to_str().unwrap()
        )],
    );
    assert!(
        matches!(&resumed.sandbox, SandboxPolicy::WorkspaceWrite { writable_roots, .. } if writable_roots.is_empty())
    );
    let existing = response_value(
        execute(
            &handle,
            call("task", "feature/task"),
            &base,
            features,
            &events,
        )
        .await,
    )?;
    assert_eq!(existing["state"], "existing", "{existing}");
    assert_eq!(existing["threadId"], thread_id);
    Ok(())
}

fn response_value(response: DynamicToolCallResponse) -> color_eyre::Result<Value> {
    color_eyre::eyre::ensure!(response.success, "{response:?}");
    let [DynamicToolCallOutputContentItem::InputText { text }] = &response.content_items[..] else {
        panic!("expected one text response");
    };
    Ok(serde_json::from_str(text)?)
}
