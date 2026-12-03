//! Provision project-owned worktrees and launch ordinary, resumable threads.

use super::MAX_DELEGATED_INPUT_BYTES;
use super::MAX_INPUT_BYTES;
use super::background_turn_program;
use super::delegated_prompt;
use super::failure_response;
use super::parse_arguments;
use super::read_thread;
use super::register_background_thread;
use super::request;
use super::start_turn;
use super::success_response;
use super::validate_prompt;
use crate::app_event_sender::AppEventSender;
use anyhow::Context;
use anyhow::Result;
use anyhow::ensure;
use codex_app_server_client::AppServerRequestHandle;
use codex_app_server_protocol::ClientRequest;
use codex_app_server_protocol::DynamicToolCallParams;
use codex_app_server_protocol::DynamicToolCallResponse;
use codex_app_server_protocol::DynamicToolFunctionSpec;
use codex_app_server_protocol::DynamicToolSpec;
use codex_app_server_protocol::RequestId;
use codex_app_server_protocol::SandboxPolicy;
use codex_app_server_protocol::Thread;
use codex_app_server_protocol::ThreadArchiveParams;
use codex_app_server_protocol::ThreadArchiveResponse;
use codex_app_server_protocol::ThreadAttachmentAddParams;
use codex_app_server_protocol::ThreadAttachmentAddResponse;
use codex_app_server_protocol::ThreadAttachmentOwnerListParams;
use codex_app_server_protocol::ThreadAttachmentOwnerListResponse;
use codex_app_server_protocol::ThreadHistoryMode;
use codex_app_server_protocol::ThreadSetNameParams;
use codex_app_server_protocol::ThreadSetNameResponse;
use codex_app_server_protocol::ThreadSource;
use codex_app_server_protocol::ThreadStartParams;
use codex_app_server_protocol::ThreadStartResponse;
use codex_app_server_protocol::TurnStartParams;
use codex_features::Features;
use codex_utils_path_uri::LegacyAppPathString;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use std::collections::HashMap;
use std::fs::File;
use std::path::Path;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use uuid::Uuid;

pub(crate) const TOOL_NAME: &str = "start_worktree_worker";
pub(crate) const CONFIG_FILE: &str = "worktree-workers.toml";
const THREAD_SOURCE: &str = "worktree_worker";
const MAX_NAME_LEN: usize = 80;
const MAX_CHECKOUT_OUTPUT: u64 = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Arguments {
    name: String,
    branch: Option<String>,
    prompt: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    projects: HashMap<PathBuf, Project>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Project {
    provisioner: PathBuf,
    worktree_root: PathBuf,
    #[serde(default)]
    accepts_branch: bool,
    worker_permissions: Option<String>,
}

struct Checkout {
    path: PathBuf,
    branch: String,
    container: PathBuf,
}

pub(crate) fn spec() -> DynamicToolSpec {
    DynamicToolSpec::Function(DynamicToolFunctionSpec {
        name: TOOL_NAME.to_string(),
        description: "Run the project's configured worktree provisioner and start a resumable Codex worker in the resulting checkout. Requires an explicit user request. If a worker already exists for the checkout, return its thread ID without sending the prompt again."
            .to_string(),
        input_schema: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "name": {"type": "string", "pattern": "^[A-Za-z0-9][A-Za-z0-9._-]*$", "maxLength": MAX_NAME_LEN},
                "branch": {"type": "string", "description": "Optional branch argument, for provisioners configured to accept one.", "maxLength": 128},
                "prompt": {"type": "string", "minLength": 1, "maxLength": MAX_INPUT_BYTES}
            },
            "required": ["name", "prompt"]
        }),
        defer_loading: true,
    })
}

pub(crate) async fn execute(
    handle: &AppServerRequestHandle,
    params: DynamicToolCallParams,
    codex_home: &Path,
    features: &Features,
    app_event_tx: &AppEventSender,
) -> DynamicToolCallResponse {
    let result = start(handle, params, codex_home, features, app_event_tx).await;
    match result
        .map_err(|error| format!("{error:#}"))
        .and_then(success_response)
    {
        Ok(response) => response,
        Err(error) => failure_response(error),
    }
}

async fn start(
    handle: &AppServerRequestHandle,
    params: DynamicToolCallParams,
    codex_home: &Path,
    features: &Features,
    app_event_tx: &AppEventSender,
) -> Result<Value> {
    let args: Arguments = parse_arguments(params.arguments).map_err(anyhow::Error::msg)?;
    validate_name(&args.name)?;
    validate_prompt(&args.prompt, MAX_INPUT_BYTES).map_err(anyhow::Error::msg)?;
    let prompt = delegated_prompt(&params.thread_id, &args.prompt);
    validate_prompt(&prompt, MAX_DELEGATED_INPUT_BYTES).map_err(anyhow::Error::msg)?;
    let source = read_thread(handle, &params.thread_id)
        .await
        .map_err(anyhow::Error::msg)?;
    ensure!(
        !source.ephemeral
            && !matches!(&source.thread_source, Some(ThreadSource::Feature(feature))
                if feature == crate::app_server_session::ATTACHED_SIDE_CHAT_SOURCE)
            && matches!(source.environments.as_deref(), Some([environment])
                if environment.environment_id == codex_exec_server::LOCAL_ENVIRONMENT_ID
                    && environment.cwd == source.cwd),
        "Worktree workers require a durable local coordinator thread"
    );
    let source_path = codex_worktree::repository_root(source.cwd.as_path())?;
    let config_path = codex_home.join(CONFIG_FILE);
    let settings: Settings = toml::from_str(
        &std::fs::read_to_string(&config_path)
            .with_context(|| format!("Read {}", config_path.display()))?,
    )
    .with_context(|| format!("Parse {}", config_path.display()))?;
    let project = settings.projects.get(&source_path).with_context(|| {
        format!(
            "No worktree provisioner configured for {}",
            source_path.display()
        )
    })?;

    // The lock spans provisioning and start, including across TUIs using this
    // Codex home. A terminated TUI automatically releases its lock.
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(codex_home.join("worktree-workers.lock"))?;
    lock.try_lock()
        .context("Another worktree launch is in progress")?;
    let checkout = project.provision(&source_path, &args).await?;
    let path = checkout
        .path
        .to_str()
        .context("Worktree path must be UTF-8")?;
    if let Some(thread) = find_worker(handle, path).await? {
        return Ok(worker_result(&checkout, &thread.id, "existing", None));
    }

    let (started, _, task_tools_available) =
        crate::app_server_session::request_thread_start_with_history_fallback(
            handle,
            request_id(),
            ThreadStartParams {
                model: source.model,
                model_provider: Some(source.model_provider),
                cwd: Some(path.to_owned()),
                runtime_workspace_roots: Some(vec![LegacyAppPathString::from_string(path)]),
                permissions: Some(
                    project
                        .worker_permissions
                        .as_deref()
                        .unwrap_or(":workspace")
                        .to_owned(),
                ),
                ephemeral: Some(false),
                history_mode: Some(ThreadHistoryMode::Paginated),
                thread_source: Some(ThreadSource::Feature(THREAD_SOURCE.to_owned())),
                project_id: source.project_id,
                ..ThreadStartParams::default()
            },
        )
        .await
        .with_context(|| format!("Could not start a worker in {}", checkout.path.display()))?;
    let id = started.thread.id.clone();
    if let Err(error) = check_permissions(&started, &source_path, &checkout) {
        if let Err(archive_error) =
            request::<ThreadArchiveResponse>(handle, |request_id| ClientRequest::ThreadArchive {
                request_id,
                params: ThreadArchiveParams { thread_id: id },
            })
            .await
        {
            tracing::warn!(%archive_error, "failed to archive blocked worktree worker");
        }
        return Err(error);
    }
    let assignment = async {
        // Naming persists even a worker that has not received its first turn.
        request::<ThreadSetNameResponse>(handle, |request_id| ClientRequest::ThreadSetName {
            request_id,
            params: ThreadSetNameParams {
                thread_id: id.clone(),
                name: args.name,
            },
        })
        .await?;
        request::<ThreadAttachmentAddResponse>(handle, |request_id| {
            ClientRequest::ThreadAttachmentAdd {
                request_id,
                params: ThreadAttachmentAddParams {
                    thread_id: id.clone(),
                    attachment_type: THREAD_SOURCE.to_owned(),
                    identity_key: path.to_owned(),
                    payload: json!({"coordinatorThreadId": source.id, "branch": checkout.branch}),
                },
            }
        })
        .await?;
        launch_assignment(
            handle,
            features,
            app_event_tx,
            started,
            task_tools_available,
            prompt,
        )
        .await
    }
    .await;
    if let Err(error) = assignment {
        return Ok(worker_result(
            &checkout,
            &id,
            "assignment_error",
            Some(error),
        ));
    }
    Ok(worker_result(&checkout, &id, "started", None))
}

fn validate_name(name: &str) -> Result<()> {
    ensure!(
        name.len() <= MAX_NAME_LEN
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
        "Worktree name must start with a letter or digit and contain at most {MAX_NAME_LEN} letters, digits, dots, dashes, or underscores"
    );
    Ok(())
}

impl Project {
    async fn provision(&self, source: &Path, args: &Arguments) -> Result<Checkout> {
        ensure!(
            self.provisioner.is_absolute() && self.worktree_root.is_absolute(),
            "Provisioner and worktree root must be absolute paths"
        );
        let executable = dunce::canonicalize(&self.provisioner).context("Resolve provisioner")?;
        ensure!(
            executable.is_file() && !executable.starts_with(source),
            "Provisioner must be a file outside the coordinator checkout"
        );
        if let Some(branch) = args.branch.as_deref() {
            ensure!(
                self.accepts_branch,
                "This project's provisioner takes only a name"
            );
            ensure!(
                !branch.is_empty()
                    && branch.len() <= 128
                    && !branch.starts_with('-')
                    && !branch.chars().any(char::is_control),
                "Invalid provisioner branch argument"
            );
        }
        if let Ok(container) = dunce::canonicalize(&self.worktree_root) {
            ensure!(
                !executable.starts_with(&container),
                "Provisioner must be outside the worktree root"
            );
            ensure_disjoint(source, &container)?;
        }

        let mut command = Command::new(&executable);
        command
            .current_dir(source)
            .arg(&args.name)
            .args(args.branch.as_deref())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().context("Run worktree provisioner")?;
        let mut stdout = child.stdout.take().context("Read provisioner stdout")?;
        let mut output = Vec::new();
        let status = tokio::time::timeout(Duration::from_secs(120), async {
            (&mut stdout)
                .take(MAX_CHECKOUT_OUTPUT + 1)
                .read_to_end(&mut output)
                .await?;
            ensure!(
                output.len() as u64 <= MAX_CHECKOUT_OUTPUT,
                "Provisioner path output is too large"
            );
            Ok::<_, anyhow::Error>(child.wait().await?)
        })
        .await
        .context("Worktree provisioner timed out")??;
        ensure!(
            status.success(),
            "Worktree provisioner exited with {status}"
        );
        let path = std::str::from_utf8(&output)?.trim_end_matches(['\r', '\n']);
        ensure!(
            !path.contains(['\r', '\n', '\0']) && Path::new(path).is_absolute(),
            "Provisioner must print one absolute checkout path"
        );
        let path = dunce::canonicalize(path).context("Resolve returned worktree")?;
        let container =
            dunce::canonicalize(&self.worktree_root).context("Resolve worktree root")?;
        ensure_disjoint(source, &container)?;
        ensure!(
            path != container && path.starts_with(&container),
            "Worktree is outside the configured worktree root"
        );
        let branch = codex_worktree::registered_worktree_branch(source, &path)?;
        Ok(Checkout {
            path,
            branch,
            container,
        })
    }
}

fn ensure_disjoint(source: &Path, container: &Path) -> Result<()> {
    ensure!(
        !source.starts_with(container) && !container.starts_with(source),
        "The coordinator checkout and the worktree root must be separate"
    );
    Ok(())
}

fn check_permissions(
    started: &ThreadStartResponse,
    source: &Path,
    checkout: &Checkout,
) -> Result<()> {
    let SandboxPolicy::WorkspaceWrite {
        writable_roots,
        exclude_tmpdir_env_var,
        exclude_slash_tmp,
        ..
    } = &started.sandbox
    else {
        anyhow::bail!("Worker requires a workspace-write permission profile");
    };
    ensure!(
        started.cwd.as_path() == checkout.path
            && matches!(started.runtime_workspace_roots.as_slice(), [root] if root.as_path() == checkout.path),
        "Worker reported an unexpected workspace root"
    );
    let mut roots = writable_roots
        .iter()
        .map(|root| root.as_path().to_path_buf())
        .collect::<Vec<_>>();
    if !exclude_tmpdir_env_var {
        roots.push(std::env::temp_dir());
    }
    if !exclude_slash_tmp && cfg!(unix) {
        roots.push(PathBuf::from("/tmp"));
    }
    for root in roots {
        let root = dunce::canonicalize(&root).unwrap_or(root);
        ensure!(
            !root.starts_with(source)
                && !source.starts_with(&root)
                && (!(root.starts_with(&checkout.container)
                    || checkout.container.starts_with(&root))
                    || root.starts_with(&checkout.path)),
            "Worker permission profile grants writes outside its checkout within the project"
        );
    }
    Ok(())
}

async fn find_worker(handle: &AppServerRequestHandle, path: &str) -> Result<Option<Thread>> {
    let mut cursor = None;
    loop {
        let page: ThreadAttachmentOwnerListResponse = request(handle, |request_id| {
            ClientRequest::ThreadAttachmentOwnerList {
                request_id,
                params: ThreadAttachmentOwnerListParams {
                    attachment_type: THREAD_SOURCE.to_owned(),
                    identity_key: path.to_owned(),
                    archived: Some(false),
                    cursor: cursor.clone(),
                    limit: Some(50),
                },
            }
        })
        .await
        .map_err(anyhow::Error::msg)?;
        for owner in page.data {
            let thread = read_thread(handle, &owner.thread_id)
                .await
                .map_err(anyhow::Error::msg)?;
            // Forking a thread can copy its attachments.
            if thread.forked_from_id.is_some() {
                continue;
            }
            ensure!(
                thread.cwd.as_path() == Path::new(path)
                    && matches!(&thread.thread_source, Some(ThreadSource::Feature(feature)) if feature == THREAD_SOURCE),
                "The existing worker {} no longer matches this checkout",
                thread.id
            );
            return Ok(Some(thread));
        }
        let Some(next) = page.next_cursor else {
            return Ok(None);
        };
        cursor = Some(next);
    }
}

async fn launch_assignment(
    handle: &AppServerRequestHandle,
    features: &Features,
    app_event_tx: &AppEventSender,
    started: ThreadStartResponse,
    task_tools_available: bool,
    prompt: String,
) -> std::result::Result<(), String> {
    let thread_id = started.thread.id.clone();
    let daybreak_enabled = started.thread.daybreak_enabled.unwrap_or(false);
    register_background_thread(Some(app_event_tx), started.thread, task_tools_available).await?;
    let cyber_access_program = background_turn_program(
        features,
        handle,
        &thread_id,
        &started.model,
        &started.model_provider,
        daybreak_enabled,
    )
    .await?;
    start_turn(
        handle,
        &thread_id,
        "create_thread",
        prompt,
        /*model*/ None,
        TurnStartParams::default(),
        cyber_access_program,
    )
    .await?;
    Ok(())
}

fn request_id() -> RequestId {
    RequestId::String(format!("tui-worktree-worker-{}", Uuid::new_v4()))
}

fn worker_result(checkout: &Checkout, id: &str, state: &str, error: Option<String>) -> Value {
    json!({
        "threadId": id,
        "worktreePath": checkout.path,
        "branch": checkout.branch,
        "state": state,
        "error": error,
    })
}

#[cfg(all(test, unix))]
#[path = "worktree_workers_tests.rs"]
mod tests;
