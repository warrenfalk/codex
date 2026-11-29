use codex_model_provider_info::ModelProviderInfo;
use codex_responses_chat_completions_proxy::BackendCapabilities;
use codex_responses_chat_completions_proxy::EmbeddedProxy;
use codex_responses_chat_completions_proxy::PromptCacheKeyPolicy;
use codex_responses_chat_completions_proxy::ProxyConfig;
use codex_responses_chat_completions_proxy::ReasoningContentPolicy;
use codex_responses_chat_completions_proxy::start_embedded;
use codex_responses_chat_completions_proxy::start_embedded_claude;
use codex_responses_chat_completions_proxy::start_embedded_gemini;
use std::net::IpAddr;
use std::net::Ipv4Addr;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

pub const KIMI_K3_MODEL_ID: &str = "kimi-k3";
pub const KIMI_PROVIDER_ID: &str = "kimi";
pub const GEMINI_4_NEON_MODEL_ID: &str = "gemini-4-neon";
pub const GEMINI_STANDALONE_MODEL_ID: &str = "gemini-4-neon-local";
pub const GEMINI_PROVIDER_ID: &str = "gemini";
pub const CLAUDE_AGENT_PROVIDER_ID: &str = "claude-agent";
pub const CLAUDE_AGENT_SONNET_MODEL_ID: &str = "claude-agent-sonnet";
pub const CLAUDE_AGENT_OPUS_MODEL_ID: &str = "claude-agent-opus";
pub const CLAUDE_AGENT_FABLE_MODEL_ID: &str = "claude-agent-fable-5-2";
pub use codex_responses_chat_completions_proxy::GEMINI_REPLAY_PREFIX;

const KIMI_CHAT_COMPLETIONS_URL: &str = "https://api.moonshot.ai/v1/chat/completions";
const KIMI_CREDENTIAL_FILE: &str = ".kimi-codex";
const KIMI_CREDENTIAL_VARIABLE: &str = "API_KEY";
const GEMINI_GENERATE_CONTENT_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models/gemini-4-neon:streamGenerateContent?alt=sse";
const GEMINI_CREDENTIAL_FILE: &str = ".gemini-codex";
const GEMINI_CREDENTIAL_VARIABLE: &str = "GEMINI_API_KEY";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InferenceProfile {
    KimiK3,
    Gemini4Neon,
    ClaudeAgent,
}

impl InferenceProfile {
    pub fn provider_id(self) -> &'static str {
        match self {
            Self::KimiK3 => KIMI_PROVIDER_ID,
            Self::Gemini4Neon => GEMINI_PROVIDER_ID,
            Self::ClaudeAgent => CLAUDE_AGENT_PROVIDER_ID,
        }
    }
}

#[derive(Clone, Copy)]
enum ApiKeyProfile {
    Kimi,
    Gemini,
}

impl ApiKeyProfile {
    fn inference_profile(self) -> InferenceProfile {
        match self {
            Self::Kimi => InferenceProfile::KimiK3,
            Self::Gemini => InferenceProfile::Gemini4Neon,
        }
    }

    fn credential_file(self) -> &'static str {
        match self {
            Self::Kimi => KIMI_CREDENTIAL_FILE,
            Self::Gemini => GEMINI_CREDENTIAL_FILE,
        }
    }

    fn credential_variable(self) -> &'static str {
        match self {
            Self::Kimi => KIMI_CREDENTIAL_VARIABLE,
            Self::Gemini => GEMINI_CREDENTIAL_VARIABLE,
        }
    }

    fn missing_credential(self) -> InferenceProfileError {
        match self {
            Self::Kimi => InferenceProfileError::MissingKimiCredential,
            Self::Gemini => InferenceProfileError::MissingGeminiCredential,
        }
    }
}

#[derive(Debug)]
pub struct ResolvedProvider {
    pub id: String,
    pub info: ModelProviderInfo,
    pub profile: Option<InferenceProfile>,
}

#[derive(Debug, thiserror::Error)]
pub enum InferenceProfileError {
    #[error(
        "Kimi K3 requires a Kimi Open Platform API key. Create ~/.kimi-codex with a non-empty API_KEY=<key> entry."
    )]
    MissingKimiCredential,
    #[error(
        "Gemini 4 Neon requires a Gemini API key. Create ~/.gemini-codex with a non-empty GEMINI_API_KEY=<key> entry."
    )]
    MissingGeminiCredential,
    #[error("failed to read ~/{file}: {message}")]
    InvalidCredentialFile { file: &'static str, message: String },
    #[error("failed to start the embedded {provider} Responses adapter: {message}")]
    AdapterStartup {
        provider: &'static str,
        message: String,
    },
    #[error("the inference profile runtime lock is poisoned")]
    RuntimeLockPoisoned,
    #[error("Model provider `{selected}` is not allowed; requirements select `{required}`.")]
    RequiredProvider { selected: String, required: String },
}

#[derive(Debug)]
pub struct InferenceProfileRuntime {
    kimi: ProfileAdapter,
    gemini: ProfileAdapter,
    claude: Mutex<Option<(EmbeddedProxy, ModelProviderInfo)>>,
    claude_sdk_dir: Option<PathBuf>,
    claude_executable: Option<PathBuf>,
}

#[derive(Debug)]
struct ProfileAdapter {
    credential_path: Option<PathBuf>,
    proxy: Mutex<Option<EmbeddedProxy>>,
}

impl Default for InferenceProfileRuntime {
    fn default() -> Self {
        let home = dirs::home_dir();
        let adapter = |profile: ApiKeyProfile| ProfileAdapter {
            credential_path: home
                .as_ref()
                .map(|home| home.join(profile.credential_file())),
            proxy: Mutex::new(None),
        };
        Self {
            kimi: adapter(ApiKeyProfile::Kimi),
            gemini: adapter(ApiKeyProfile::Gemini),
            claude: Mutex::new(None),
            claude_sdk_dir: std::env::var_os("CODEX_CLAUDE_AGENT_SDK_DIR")
                .map(PathBuf::from)
                .or_else(|| home.map(|home| home.join(".codex/claude-agent"))),
            claude_executable: std::env::var_os("CODEX_CLAUDE_PATH").map(PathBuf::from),
        }
    }
}

impl InferenceProfileRuntime {
    /// Selects the local Claude Agent SDK and Claude Code executable for this runtime.
    pub fn with_claude_agent(sdk_dir: PathBuf, executable: PathBuf) -> Self {
        Self {
            claude_sdk_dir: Some(sdk_dir),
            claude_executable: Some(executable),
            ..Self::default()
        }
    }

    /// Creates a runtime that loads the Kimi credential from an explicit file.
    pub fn with_kimi_credential_file(path: impl Into<PathBuf>) -> Self {
        Self::with_credential_file(InferenceProfile::KimiK3, path)
    }

    /// Overrides the credential location for a single built-in profile.
    pub fn with_credential_file(profile: InferenceProfile, path: impl Into<PathBuf>) -> Self {
        let mut runtime = Self::default();
        let adapter = match profile {
            InferenceProfile::KimiK3 => Some(&mut runtime.kimi),
            InferenceProfile::Gemini4Neon => Some(&mut runtime.gemini),
            InferenceProfile::ClaudeAgent => None,
        };
        if let Some(adapter) = adapter {
            adapter.credential_path = Some(path.into());
        }
        runtime
    }

    pub fn resolve_provider(
        &self,
        model: &str,
        baseline_provider_id: &str,
        baseline_provider: &ModelProviderInfo,
        required_provider: Option<&str>,
    ) -> Result<ResolvedProvider, InferenceProfileError> {
        let selected = effective_provider_id(model, baseline_provider_id);
        if let Some(required) = required_provider
            && selected != required
        {
            return Err(InferenceProfileError::RequiredProvider {
                selected: selected.to_string(),
                required: required.to_string(),
            });
        }
        match inference_profile_for_model(model) {
            Some(InferenceProfile::KimiK3) => self.kimi.resolve(ApiKeyProfile::Kimi),
            Some(InferenceProfile::Gemini4Neon) => self.gemini.resolve(ApiKeyProfile::Gemini),
            Some(InferenceProfile::ClaudeAgent) => {
                let mut runtime = self
                    .claude
                    .lock()
                    .map_err(|_| InferenceProfileError::RuntimeLockPoisoned)?;
                if runtime.is_none() {
                    let startup_error = |message| InferenceProfileError::AdapterStartup {
                        provider: CLAUDE_AGENT_PROVIDER_ID,
                        message,
                    };
                    let sdk_dir = self.claude_sdk_dir.clone()
                            .ok_or_else(|| startup_error("Set CODEX_CLAUDE_AGENT_SDK_DIR to the Claude Agent SDK installation directory.".to_string()))?;
                    let (proxy, token) =
                        start_embedded_claude(sdk_dir, self.claude_executable.clone())
                            .map_err(|error| startup_error(error.to_string()))?;
                    let info = ModelProviderInfo {
                        name: "Claude Agent via local Claude Code".to_string(),
                        base_url: Some(proxy.base_url()),
                        experimental_bearer_token: Some(token.into()),
                        stream_idle_timeout_ms: Some(300_000),
                        ..ModelProviderInfo::default()
                    };
                    *runtime = Some((proxy, info));
                }
                let (_, info) =
                    runtime
                        .as_ref()
                        .ok_or_else(|| InferenceProfileError::AdapterStartup {
                            provider: CLAUDE_AGENT_PROVIDER_ID,
                            message: "adapter did not remain available after startup".to_string(),
                        })?;
                Ok(ResolvedProvider {
                    id: selected.to_string(),
                    info: info.clone(),
                    profile: Some(InferenceProfile::ClaudeAgent),
                })
            }
            None => Ok(ResolvedProvider {
                id: baseline_provider_id.to_string(),
                info: baseline_provider.clone(),
                profile: None,
            }),
        }
    }
}

impl ProfileAdapter {
    fn resolve(&self, profile: ApiKeyProfile) -> Result<ResolvedProvider, InferenceProfileError> {
        let inference_profile = profile.inference_profile();
        let mut proxy = self
            .proxy
            .lock()
            .map_err(|_| InferenceProfileError::RuntimeLockPoisoned)?;
        if proxy.is_none() {
            let credential_path = self
                .credential_path
                .as_deref()
                .ok_or_else(|| profile.missing_credential())?;
            let api_key = read_api_key(profile, credential_path)?;
            let started = match profile {
                ApiKeyProfile::Kimi => start_embedded(kimi_proxy_config(api_key)),
                ApiKeyProfile::Gemini => start_embedded_gemini(ProxyConfig {
                    listen_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    port: 0,
                    upstream_url: GEMINI_GENERATE_CONTENT_URL.to_string(),
                    upstream_model: None,
                    upstream_bearer: Some(api_key),
                    forward_inbound_authorization: false,
                    server_info: None,
                    request_timeout: Duration::from_secs(120),
                    stream_idle_timeout: Duration::from_secs(300),
                    capabilities: BackendCapabilities::default(),
                }),
            };
            *proxy = Some(
                started.map_err(|error| InferenceProfileError::AdapterStartup {
                    provider: inference_profile.provider_id(),
                    message: error.to_string(),
                })?,
            );
        }
        let base_url = proxy.as_ref().map(EmbeddedProxy::base_url).ok_or_else(|| {
            InferenceProfileError::AdapterStartup {
                provider: inference_profile.provider_id(),
                message: "adapter did not remain available after startup".to_string(),
            }
        })?;
        Ok(ResolvedProvider {
            id: inference_profile.provider_id().to_string(),
            info: ModelProviderInfo {
                name: match profile {
                    ApiKeyProfile::Kimi => "Kimi K3 via embedded Chat Completions adapter",
                    ApiKeyProfile::Gemini => "Gemini 4 Neon via embedded GenerateContent adapter",
                }
                .to_string(),
                base_url: Some(base_url),
                stream_idle_timeout_ms: Some(300_000),
                ..ModelProviderInfo::default()
            },
            profile: Some(inference_profile),
        })
    }
}

pub fn inference_profile_for_model(model: &str) -> Option<InferenceProfile> {
    match model {
        KIMI_K3_MODEL_ID => Some(InferenceProfile::KimiK3),
        GEMINI_4_NEON_MODEL_ID => Some(InferenceProfile::Gemini4Neon),
        CLAUDE_AGENT_SONNET_MODEL_ID | CLAUDE_AGENT_OPUS_MODEL_ID | CLAUDE_AGENT_FABLE_MODEL_ID => {
            Some(InferenceProfile::ClaudeAgent)
        }
        _ => None,
    }
}

pub fn is_gemini_adapter_model(model: &str) -> bool {
    matches!(model, GEMINI_4_NEON_MODEL_ID | GEMINI_STANDALONE_MODEL_ID)
}

pub fn effective_provider_id<'a>(model: &str, baseline_provider_id: &'a str) -> &'a str {
    match inference_profile_for_model(model) {
        Some(profile) => profile.provider_id(),
        None => baseline_provider_id,
    }
}

fn read_api_key(profile: ApiKeyProfile, path: &Path) -> Result<String, InferenceProfileError> {
    let invalid = || InferenceProfileError::InvalidCredentialFile {
        file: profile.credential_file(),
        message: "credential file must be readable and contain valid dotenv entries".to_string(),
    };
    let entries = dotenvy::from_path_iter(path).map_err(|error| {
        if error.not_found() {
            profile.missing_credential()
        } else {
            invalid()
        }
    })?;
    for entry in entries {
        let (name, value) = entry.map_err(|_| invalid())?;
        if name == profile.credential_variable() && !value.trim().is_empty() {
            return Ok(value);
        }
    }
    Err(profile.missing_credential())
}

fn kimi_proxy_config(api_key: String) -> ProxyConfig {
    ProxyConfig {
        listen_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        port: 0,
        upstream_url: KIMI_CHAT_COMPLETIONS_URL.to_string(),
        upstream_model: Some(KIMI_K3_MODEL_ID.to_string()),
        upstream_bearer: Some(api_key),
        forward_inbound_authorization: false,
        server_info: None,
        request_timeout: Duration::from_secs(2 * 60 * 60),
        stream_idle_timeout: Duration::from_secs(5 * 60),
        capabilities: BackendCapabilities {
            developer_role: false,
            image_input: true,
            image_tool_output: true,
            parallel_tool_calls: true,
            prompt_cache_key: PromptCacheKeyPolicy::Forward,
            reasoning_content: ReasoningContentPolicy::Plaintext,
            reasoning_effort: true,
            streaming: true,
            structured_output: true,
        },
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
