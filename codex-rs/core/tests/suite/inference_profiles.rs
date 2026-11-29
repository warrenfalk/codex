use anyhow::Result;
use codex_config::test_support::CloudConfigBundleFixture;
use codex_core::config::ConfigBuilder;
use codex_core::config::ConfigOverrides;
use codex_inference_profiles::CLAUDE_AGENT_FABLE_MODEL_ID;
use codex_inference_profiles::CLAUDE_AGENT_PROVIDER_ID;
use codex_inference_profiles::GEMINI_4_NEON_MODEL_ID;
use codex_inference_profiles::GEMINI_PROVIDER_ID;
use codex_inference_profiles::InferenceProfile;
use codex_inference_profiles::InferenceProfileRuntime;
use codex_inference_profiles::KIMI_K3_MODEL_ID;
use codex_inference_profiles::KIMI_PROVIDER_ID;
use codex_protocol::dynamic_tools::DynamicToolCallOutputContentItem;
use codex_protocol::dynamic_tools::DynamicToolFunctionSpec;
use codex_protocol::dynamic_tools::DynamicToolNamespaceSpec;
use codex_protocol::dynamic_tools::DynamicToolNamespaceTool;
use codex_protocol::dynamic_tools::DynamicToolResponse;
use codex_protocol::dynamic_tools::DynamicToolSpec;
use codex_protocol::protocol::EventMsg;
use codex_protocol::protocol::Op;
use codex_protocol::protocol::RateLimitWindow;
use codex_protocol::protocol::ThreadSettingsOverrides;
use codex_protocol::turn_input::TurnInputRequest;
use codex_protocol::user_input::UserInput;
use core_test_support::responses::start_mock_server;
use core_test_support::test_codex::test_codex;
use pretty_assertions::assert_eq;
use serde_json::json;
use tempfile::tempdir;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_agent_continues_codex_tools_and_uses_codex_compaction() -> Result<()> {
    let node = std::env::var_os("CODEX_CLAUDE_NODE_PATH").unwrap_or_else(|| "node".into());
    if std::process::Command::new(node)
        .arg("--version")
        .output()
        .is_err()
    {
        // Node is an optional runtime dependency for this provider.
        return Ok(());
    }
    let directory = tempdir()?;
    let sdk = directory
        .path()
        .join("node_modules/@anthropic-ai/claude-agent-sdk");
    let mcp = directory
        .path()
        .join("node_modules/@modelcontextprotocol/sdk");
    for path in [&sdk, &mcp] {
        std::fs::create_dir_all(path)?;
    }
    std::fs::write(
        sdk.join("package.json"),
        r#"{"type":"module","exports":"./sdk.mjs"}"#,
    )?;
    std::fs::write(
        sdk.join("sdk.mjs"),
        include_str!("inference_profiles/claude_sdk.mjs"),
    )?;
    std::fs::write(
        mcp.join("package.json"),
        r#"{"type":"module","exports":{"./server/index.js":"./server.js","./types.js":"./types.js"}}"#,
    )?;
    std::fs::write(
        mcp.join("server.js"),
        "export class Server { handlers = new Map(); setRequestHandler(name, handler) { this.handlers.set(name, handler); } }",
    )?;
    std::fs::write(
        mcp.join("types.js"),
        "export const ListToolsRequestSchema = 'list'; export const CallToolRequestSchema = 'call';",
    )?;
    let executable = std::env::current_exe()?;
    let runtime = InferenceProfileRuntime::with_claude_agent(
        directory.path().to_path_buf(),
        executable.clone(),
    );
    let server = start_mock_server().await;
    let mut builder = test_codex()
        .with_model(CLAUDE_AGENT_FABLE_MODEL_ID)
        .with_thread_extension(runtime)
        .with_config(move |config| {
            config.codex_self_exe = Some(executable);
            config.update_plan_enabled = true;
            config.allow_persistent_dynamic_tool_updates = true;
        });
    let test = builder.build_with_auto_env(&server).await?;
    let codex = &test.codex;
    codex
        .replace_dynamic_tools(vec![DynamicToolSpec::Namespace(DynamicToolNamespaceSpec {
            name: "catalog".to_string(),
            description: "The test catalog.".to_string(),
            tools: vec![DynamicToolNamespaceTool::Function(
                DynamicToolFunctionSpec {
                    name: "lookup_item".to_string(),
                    description: "Look up an item in the test catalog.".to_string(),
                    input_schema: json!({
                        "type": "object",
                        "properties": {"item": {"type": "string"}},
                        "required": ["item"],
                        "additionalProperties": false,
                    }),
                    defer_loading: false,
                },
            )],
        })])
        .await?;
    assert_eq!(
        test.session_configured.model_provider_id,
        CLAUDE_AGENT_PROVIDER_ID
    );
    let start_turn = |text: &str| {
        TurnInputRequest::user_input(vec![UserInput::Text {
            text: text.to_string(),
            text_elements: Vec::new(),
        }])
    };
    let mut claude_usage = std::collections::BTreeMap::new();
    for (prompt, expected) in [
        ("CLAUDE_TEST_FIRST_TURN", "Codex found the item."),
        ("CLAUDE_TEST_FOLLOW_UP", "Read the compacted history."),
    ] {
        codex.start_turn_if_idle(start_turn(prompt)).await?;
        let mut message = None;
        loop {
            let event =
                tokio::time::timeout(std::time::Duration::from_secs(20), codex.next_event())
                    .await??;
            match event.msg {
                EventMsg::AgentMessage(item) => message = Some(item.message),
                EventMsg::TokenCount(count) if count.info.is_none() => {
                    if let Some(snapshot) = count.rate_limits
                        && let Some(id) = snapshot.limit_id
                    {
                        assert!(
                            claude_usage
                                .insert(id, (snapshot.primary, snapshot.secondary))
                                .is_none()
                        );
                    }
                }
                EventMsg::DynamicToolCallRequest(request) => {
                    assert_eq!(request.namespace.as_deref(), Some("catalog"));
                    assert_eq!(request.tool, "lookup_item");
                    assert_eq!(request.arguments, json!({"item": "wrench"}));
                    codex
                        .submit(Op::DynamicToolResponse {
                            id: request.call_id,
                            response: DynamicToolResponse {
                                content_items: vec![DynamicToolCallOutputContentItem::InputText {
                                    text: "Found the wrench".to_string(),
                                }],
                                success: true,
                            },
                        })
                        .await?;
                }
                EventMsg::ContextCompacted(_) => anyhow::bail!("unexpected automatic compaction"),
                EventMsg::Error(error) => anyhow::bail!("{}", error.message),
                EventMsg::TurnComplete(_) => break,
                _ => {}
            }
        }
        assert_eq!(message.as_deref(), Some(expected));
        if prompt == "CLAUDE_TEST_FIRST_TURN" {
            codex.submit(Op::Compact).await?;
            loop {
                let event =
                    tokio::time::timeout(std::time::Duration::from_secs(20), codex.next_event())
                        .await??;
                match event.msg {
                    EventMsg::Error(error) => anyhow::bail!("{}", error.message),
                    EventMsg::TurnComplete(_) => break,
                    _ => {}
                }
            }
        }
    }
    assert_eq!(
        claude_usage,
        std::collections::BTreeMap::from([
            (
                "claude".to_string(),
                (
                    Some(RateLimitWindow {
                        used_percent: 32.5,
                        window_minutes: Some(300),
                        resets_at: Some(1_796_000_400),
                    }),
                    Some(RateLimitWindow {
                        used_percent: 61.0,
                        window_minutes: Some(10_080),
                        resets_at: Some(1_796_259_600),
                    }),
                ),
            ),
            (
                "claude_fable".to_string(),
                (
                    None,
                    Some(RateLimitWindow {
                        used_percent: 16.0,
                        window_minutes: Some(10_080),
                        resets_at: None,
                    })
                ),
            ),
            ("claude_opus".to_string(), (None, None)),
            ("claude_sonnet".to_string(), (None, None)),
            (
                "claude_usage_credits".to_string(),
                (
                    Some(RateLimitWindow {
                        used_percent: 12.0,
                        window_minutes: None,
                        resets_at: None,
                    }),
                    None
                ),
            ),
        ]),
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn required_provider_rejects_profile_switch_before_reading_credentials() -> Result<()> {
    let server = start_mock_server().await;
    let credentials = tempdir()?;
    let runtime =
        InferenceProfileRuntime::with_kimi_credential_file(credentials.path().join("missing.env"));
    let test = test_codex()
        .with_cloud_config_bundle(
            CloudConfigBundleFixture::loader_with_enterprise_requirement(
                "model_provider = 'openai'",
            ),
        )
        .with_thread_extension(runtime)
        .build_with_auto_env(&server)
        .await?;
    let initial_snapshot = test.codex.config_snapshot().await;
    let submission_id = test
        .codex
        .submit(Op::ThreadSettings {
            thread_settings: ThreadSettingsOverrides {
                model: Some(KIMI_K3_MODEL_ID.to_string()),
                ..Default::default()
            },
            reply: None,
        })
        .await?;
    let error = loop {
        let event = test.codex.next_event().await?;
        if event.id == submission_id
            && let EventMsg::Error(error) = event.msg
        {
            break error;
        }
    };
    assert_eq!(
        error.message,
        "invalid thread settings override: Model provider `kimi` is not allowed; requirements select `openai`."
    );
    let current_snapshot = test.codex.config_snapshot().await;
    assert_eq!(
        (current_snapshot.model, current_snapshot.model_provider_id),
        (initial_snapshot.model, initial_snapshot.model_provider_id)
    );
    Ok(())
}

#[test_case::test_case(InferenceProfile::KimiK3, KIMI_K3_MODEL_ID, KIMI_PROVIDER_ID, "API_KEY=test-key\n"; "kimi")]
#[test_case::test_case(InferenceProfile::Gemini4Neon, GEMINI_4_NEON_MODEL_ID, GEMINI_PROVIDER_ID, "GEMINI_API_KEY=test-key\n"; "gemini")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_resumes_from_persisted_effective_provider(
    profile: InferenceProfile,
    model: &str,
    provider: &str,
    credentials_text: &str,
) -> Result<()> {
    let server = start_mock_server().await;
    let credentials = tempdir()?;
    let credential_file = credentials.path().join("credentials.env");
    std::fs::write(&credential_file, credentials_text)?;
    let mut builder = test_codex().with_model(model).with_thread_extension(
        InferenceProfileRuntime::with_credential_file(profile, &credential_file),
    );
    let original = builder.build_with_auto_env(&server).await?;
    original.codex.ensure_rollout_materialized().await;
    let saved = original.codex.config_snapshot().await;

    // thread/resume feeds the saved effective model/provider back into configuration
    // loading. The derived provider must not require a static model_providers entry.
    let resumed_config = ConfigBuilder::default()
        .codex_home(original.home.path().to_path_buf())
        .harness_overrides(ConfigOverrides {
            model: Some(saved.model),
            model_provider: Some(saved.model_provider_id),
            ..Default::default()
        })
        .build()
        .await?;
    let mut options = original.start_thread_options().await;
    options.config.model = resumed_config.model;
    options.config.model_provider_id = resumed_config.model_provider_id;
    options.config.model_provider = resumed_config.model_provider;
    let thread_id = original.session_configured.thread_id;
    original.codex.shutdown_and_wait().await?;
    original.thread_manager.remove_thread(&thread_id).await;
    let history = original
        .thread_store
        .load_latest_model_context(codex_thread_store::LoadThreadHistoryParams {
            thread_id,
            include_archived: true,
        })
        .await?;
    options.initial_history =
        codex_history::InitialHistory::Resumed(codex_history::ResumedHistory {
            history_revision: history.revision,
            conversation_id: history.thread_id,
            history: std::sync::Arc::new(history.items),
            rollout_path: original.session_configured.rollout_path.clone(),
        });
    options
        .thread_extension_init
        .insert(InferenceProfileRuntime::with_credential_file(
            profile,
            &credential_file,
        ));
    let resumed = original.thread_manager.start_thread(options).await?;
    assert_eq!(
        (
            resumed.session_configured.model.as_str(),
            resumed.session_configured.model_provider_id.as_str()
        ),
        (model, provider),
    );
    resumed.thread.shutdown_and_wait().await?;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kimi_profile_selects_embedded_provider_at_session_start() -> Result<()> {
    let server = start_mock_server().await;
    let credentials = tempdir()?;
    let credential_file = credentials.path().join("kimi.env");
    std::fs::write(&credential_file, "API_KEY=test-key\n")?;
    let runtime = InferenceProfileRuntime::with_kimi_credential_file(credential_file);
    let current_exe = std::env::current_exe()?;
    let mut builder = test_codex()
        .with_model(KIMI_K3_MODEL_ID)
        .with_config(move |config| config.codex_self_exe = Some(current_exe))
        .with_thread_extension(runtime);

    let test = builder.build_with_auto_env(&server).await?;
    let snapshot = test.codex.config_snapshot().await;

    assert_eq!(test.session_configured.model, KIMI_K3_MODEL_ID);
    assert_eq!(test.session_configured.model_provider_id, KIMI_PROVIDER_ID);
    assert_eq!(snapshot.model, KIMI_K3_MODEL_ID);
    assert_eq!(snapshot.model_provider_id, KIMI_PROVIDER_ID);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_kimi_credentials_reject_model_switch_without_changing_settings() -> Result<()> {
    let server = start_mock_server().await;
    let credentials = tempdir()?;
    let runtime =
        InferenceProfileRuntime::with_kimi_credential_file(credentials.path().join("missing.env"));
    let current_exe = std::env::current_exe()?;
    let mut builder = test_codex()
        .with_config(move |config| config.codex_self_exe = Some(current_exe))
        .with_thread_extension(runtime);
    let test = builder.build_with_auto_env(&server).await?;
    let initial_snapshot = test.codex.config_snapshot().await;

    let submission_id = test
        .codex
        .submit(Op::ThreadSettings {
            thread_settings: ThreadSettingsOverrides {
                model: Some(KIMI_K3_MODEL_ID.to_string()),
                ..Default::default()
            },
            reply: None,
        })
        .await?;
    let error = loop {
        let event = test.codex.next_event().await?;
        if event.id == submission_id
            && let EventMsg::Error(error) = event.msg
        {
            break error;
        }
    };

    assert_eq!(
        error.message,
        "invalid thread settings override: Kimi K3 requires a Kimi Open Platform API key. Create ~/.kimi-codex with a non-empty API_KEY=<key> entry."
    );
    let current_snapshot = test.codex.config_snapshot().await;
    assert_eq!(
        (current_snapshot.model, current_snapshot.model_provider_id),
        (initial_snapshot.model, initial_snapshot.model_provider_id)
    );
    Ok(())
}
