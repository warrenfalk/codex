use crate::BackendCapabilities;
use crate::EmbeddedProxy;
use crate::MAX_REQUEST_BODY_BYTES;
use crate::ReasoningContentPolicy;
use crate::error::ProxyError;
use crate::protocol::ResponsesRequest;
use crate::request::translate_request;
use crate::start_embedded_router;
use crate::stream::StreamTranslator;
use crate::stream::sse;
use anyhow::Context;
use axum::Router;
use axum::body::Body;
use axum::extract::DefaultBodyLimit;
use axum::extract::State;
use axum::http::HeaderMap;
use axum::http::StatusCode;
use axum::http::header::AUTHORIZATION;
use axum::http::header::CACHE_CONTROL;
use axum::http::header::CONTENT_TYPE;
use axum::response::IntoResponse;
use axum::routing::post;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use std::convert::Infallible;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncBufReadExt;
use tokio::io::AsyncWriteExt;
use tokio::io::BufReader;
use tokio::process::Child;
use tokio::process::ChildStdin;
use tokio::process::ChildStdout;
use tokio::process::Command;
use tokio::sync::Mutex;

const WORKER: &str = include_str!("claude/worker.mjs");
const TIMEOUT: Duration = Duration::from_secs(290);

struct Adapter {
    sdk_dir: PathBuf,
    claude_path: Option<PathBuf>,
    authorization: String,
    chat: Mutex<Option<Worker>>,
}

pub fn start_embedded_claude(
    sdk_dir: PathBuf,
    claude_path: Option<PathBuf>,
) -> anyhow::Result<(EmbeddedProxy, String)> {
    anyhow::ensure!(
        [
            "@anthropic-ai/claude-agent-sdk",
            "@modelcontextprotocol/sdk",
        ]
        .iter()
        .all(|package| sdk_dir
            .join("node_modules")
            .join(package)
            .join("package.json")
            .is_file()),
        "Install the Claude Agent dependencies with npm install --prefix \"{}\" @anthropic-ai/claude-agent-sdk@0.3.301 @modelcontextprotocol/sdk@1.32.0",
        sdk_dir.display(),
    );
    let token = uuid::Uuid::new_v4().simple().to_string();
    let state = Arc::new(Adapter {
        sdk_dir,
        claude_path,
        authorization: format!("Bearer {token}"),
        chat: Mutex::new(None),
    });
    let router = Router::new()
        .route("/v1/responses", post(respond))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .with_state(state);
    Ok((
        start_embedded_router((Ipv4Addr::LOCALHOST, 0).into(), router)?,
        token,
    ))
}

async fn respond(
    State(state): State<Arc<Adapter>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<impl IntoResponse, ProxyError> {
    if headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        != Some(state.authorization.as_str())
    {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let mut request: ResponsesRequest = serde_json::from_slice(&body)
        .map_err(|error| ProxyError::invalid(format!("invalid JSON body: {error}")))?;
    let model = match request.model.as_str() {
        "claude-agent-sonnet" => "sonnet",
        "claude-agent-opus" => "opus",
        "claude-agent-fable-5-2" => "claude-fable-5-2",
        model => {
            return Err(ProxyError::invalid(format!(
                "unknown Claude Agent model {model:?}"
            )));
        }
    };
    let metadata = request.client_metadata.as_ref();
    let turn_metadata = metadata
        .and_then(|value| value.get("x-codex-turn-metadata"))
        .and_then(Value::as_str)
        .and_then(|value| serde_json::from_str::<Value>(value).ok());
    let side_call = turn_metadata
        .as_ref()
        .and_then(|value| value.get("request_kind"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kind != "turn");
    let thread = metadata
        .and_then(|value| value.get("thread_id"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    // Claude keeps its own thinking in the live session. Foreign opaque reasoning has no replay representation.
    request.input.retain(|item| item["type"] != "reasoning");
    let translated = translate_request(
        request,
        BackendCapabilities {
            developer_role: true,
            image_input: true,
            image_tool_output: true,
            parallel_tool_calls: true,
            reasoning_content: ReasoningContentPolicy::Plaintext,
            reasoning_effort: true,
            structured_output: true,
            ..BackendCapabilities::default()
        },
        Some(model),
    )?;
    let input = json!({
        "chat": translated.chat,
        "thread": thread,
        "toolNames": translated.tools.claude_tool_names(),
        "refreshUsage": !side_call && thread.is_some(),
    });
    let stream = async_stream::stream! {
        let mut events = StreamTranslator::new(ReasoningContentPolicy::Plaintext);
        yield Ok::<_, Infallible>(sse(events.created_event()));
        // Taking the child out of the slot means cancellation drops it and closes the SDK pipes.
        let mut slot = if side_call || thread.is_none() { None } else { Some(state.chat.lock().await) };
        let process = slot.as_mut().and_then(|slot| slot.take());
        match Worker::start_request(process, &state, &input).await {
            Ok(mut worker) => loop {
                match worker.read().await {
                    Ok(WorkerEvent::Chunk { chunk }) => match events.push_chunk(chunk) {
                        Ok(chunks) => for chunk in chunks { yield Ok(sse(chunk)); },
                        Err(error) => {
                            yield Ok(sse(events.failed_event(error.to_string(), "upstream_error")));
                            break;
                        }
                    },
                    Ok(WorkerEvent::RateLimits { limit_id, rate_limits }) => {
                        yield Ok(sse(json!({
                            "type": "codex.rate_limits",
                            "metered_limit_name": limit_id,
                            "rate_limits": rate_limits,
                        })));
                    }
                    Ok(WorkerEvent::Done) => {
                        match events.finish(&translated.tools) {
                            Ok(chunks) => {
                                if let Some(slot) = slot.as_mut() {
                                    **slot = Some(worker);
                                }
                                for chunk in chunks { yield Ok(sse(chunk)); }
                            }
                            Err(error) => yield Ok(sse(events.failed_event(error.to_string(), "upstream_error"))),
                        }
                        break;
                    }
                    Ok(WorkerEvent::Error { message, code }) => {
                        yield Ok(sse(events.failed_event(message, code.as_deref().unwrap_or("upstream_error"))));
                        break;
                    }
                    Err(error) => {
                        yield Ok(sse(events.failed_event(error.to_string(), "upstream_error")));
                        break;
                    }
                }
            },
            Err(error) => yield Ok(sse(events.failed_event(error.to_string(), "upstream_error"))),
        }
    };
    Ok((
        [
            (CONTENT_TYPE, "text/event-stream; charset=utf-8"),
            (CACHE_CONTROL, "no-cache"),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum WorkerEvent {
    Chunk {
        chunk: crate::protocol::ChatChunk,
    },
    RateLimits {
        limit_id: String,
        rate_limits: Value,
    },
    Done,
    Error {
        message: String,
        code: Option<String>,
    },
}

struct Worker {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Worker {
    fn spawn(adapter: &Adapter) -> anyhow::Result<Self> {
        let node = std::env::var_os("CODEX_CLAUDE_NODE_PATH").unwrap_or_else(|| "node".into());
        let mut command = Command::new(node);
        if let Some(executable) = &adapter.claude_path {
            command.env("CODEX_CLAUDE_PATH", executable);
        }
        let mut child = command
            .args(["--input-type=module", "-e", WORKER])
            .current_dir(&adapter.sdk_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context(
                "Could not start Node.js for Claude Agent. Install Node.js and put it on PATH.",
            )?;
        let input = child
            .stdin
            .take()
            .context("Claude Agent stdin is unavailable")?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .context("Claude Agent stdout is unavailable")?,
        );
        Ok(Self {
            child,
            input,
            output,
        })
    }

    async fn start_request(
        worker: Option<Self>,
        adapter: &Adapter,
        request: &Value,
    ) -> anyhow::Result<Self> {
        let mut frame = serde_json::to_vec(request)?;
        frame.push(b'\n');
        if let Some(mut worker) = worker
            && worker.child.try_wait()?.is_none()
            && worker.input.write_all(&frame).await.is_ok()
        {
            return Ok(worker);
        }
        let mut worker = Self::spawn(adapter)?;
        worker
            .input
            .write_all(&frame)
            .await
            .context("Claude Agent worker stopped while opening the request")?;
        Ok(worker)
    }

    async fn read(&mut self) -> anyhow::Result<WorkerEvent> {
        let mut line = String::new();
        let count = tokio::time::timeout(TIMEOUT, self.output.read_line(&mut line))
            .await
            .context("Claude Agent stopped sending events")??;
        anyhow::ensure!(
            count > 0,
            "Claude Agent stopped before completing the response"
        );
        serde_json::from_str(&line).context("Claude Agent sent an invalid worker event")
    }
}
