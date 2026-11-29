use codex_protocol::config_types::Personality;
use codex_protocol::config_types::ReasoningSummary;
use codex_protocol::openai_models::ApplyPatchToolType;
use codex_protocol::openai_models::ConfigShellToolType;
use codex_protocol::openai_models::InputModality;
use codex_protocol::openai_models::ModelInfo;
use codex_protocol::openai_models::ModelMessages;
use codex_protocol::openai_models::ModelVisibility;
use codex_protocol::openai_models::ReasoningEffort;
use codex_protocol::openai_models::ReasoningEffortPreset;
use codex_protocol::openai_models::TruncationMode;
use codex_protocol::openai_models::TruncationPolicyConfig;
use codex_protocol::openai_models::WebSearchToolType;
use codex_protocol::openai_models::default_input_modalities;

use crate::config::ModelsManagerConfig;
use codex_inference_profiles::CLAUDE_AGENT_FABLE_MODEL_ID;
use codex_inference_profiles::CLAUDE_AGENT_OPUS_MODEL_ID;
use codex_inference_profiles::CLAUDE_AGENT_SONNET_MODEL_ID;
use codex_inference_profiles::GEMINI_4_NEON_MODEL_ID;
use codex_inference_profiles::KIMI_K3_MODEL_ID;
use codex_inference_profiles::inference_profile_for_model;
use codex_utils_output_truncation::approx_bytes_for_tokens;
use tracing::warn;

pub const BASE_INSTRUCTIONS: &str = include_str!("../prompt.md");
const PERSONALITY_SECTION_HEADER: &str = "# Personality";

pub fn with_config_overrides(mut model: ModelInfo, config: &ModelsManagerConfig) -> ModelInfo {
    if let Some(context_window) = config.model_context_window {
        model.context_window = Some(
            model
                .max_context_window
                .map_or(context_window, |max_context_window| {
                    context_window.min(max_context_window)
                }),
        );
    }
    if let Some(auto_compact_token_limit) = config.model_auto_compact_token_limit {
        model.auto_compact_token_limit = Some(auto_compact_token_limit);
    }
    if let Some(token_limit) = config.tool_output_token_limit {
        model.truncation_policy = match model.truncation_policy.mode {
            TruncationMode::Bytes => {
                let byte_limit =
                    i64::try_from(approx_bytes_for_tokens(token_limit)).unwrap_or(i64::MAX);
                TruncationPolicyConfig::bytes(byte_limit)
            }
            TruncationMode::Tokens => {
                let limit = i64::try_from(token_limit).unwrap_or(i64::MAX);
                TruncationPolicyConfig::tokens(limit)
            }
        };
    }

    if let Some(base_instructions) = &config.base_instructions {
        let model_messages = model.model_messages.get_or_insert_default();
        model_messages.instructions_template = Some(base_instructions.clone());
    } else if config.personality == Some(Personality::None)
        && let Some(instructions_template) = model
            .model_messages
            .as_mut()
            .and_then(|messages| messages.instructions_template.as_mut())
    {
        *instructions_template = strip_personality_section(std::mem::take(instructions_template));
    }

    model
}

fn strip_personality_section(mut instructions: String) -> String {
    let mut section_start = None;
    let mut section_end = None;
    let mut offset = 0;

    for line_with_ending in instructions.split_inclusive('\n') {
        let line = match line_with_ending.strip_suffix('\n') {
            Some(line) => line.strip_suffix('\r').unwrap_or(line),
            None => line_with_ending,
        };
        if section_start.is_some() {
            if is_h1_heading(line) {
                section_end = Some(offset);
                break;
            }
        } else if line == PERSONALITY_SECTION_HEADER {
            section_start = Some(offset);
        }
        offset += line_with_ending.len();
    }

    if let Some(section_start) = section_start {
        let section_end = section_end.unwrap_or(instructions.len());
        instructions.replace_range(section_start..section_end, "");
    }

    instructions
}

fn is_h1_heading(line: &str) -> bool {
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')
}

/// Build a minimal fallback model descriptor for missing/unknown slugs.
pub fn model_info_from_slug(slug: &str) -> ModelInfo {
    warn!("Unknown model {slug} is used. This will use fallback model metadata.");
    base_model_info(slug)
}

pub fn kimi_k3_model_info() -> ModelInfo {
    let mut model = base_model_info(KIMI_K3_MODEL_ID);
    model.display_name = "Kimi K3".to_string();
    model.description = Some(
        "Moonshot AI flagship model with deep reasoning and a 1M-token context window.".to_string(),
    );
    model.default_reasoning_level = Some(ReasoningEffort::Max);
    model.supported_reasoning_levels = vec![ReasoningEffortPreset {
        effort: ReasoningEffort::Max,
        description: "Kimi K3's supported reasoning level".to_string(),
    }];
    model.shell_type = ConfigShellToolType::UnifiedExec;
    model.visibility = ModelVisibility::List;
    model.supported_in_api = true;
    model.priority = 50;
    model.supports_reasoning_summary_parameter = true;
    model.default_reasoning_summary = ReasoningSummary::None;
    model.apply_patch_tool_type = Some(ApplyPatchToolType::Freeform);
    model.truncation_policy = TruncationPolicyConfig::tokens(/*limit*/ 10_000);
    model.context_window = Some(1_048_576);
    model.max_context_window = Some(1_048_576);
    model.comp_hash = Some("kimi-k3".to_string());
    model.input_modalities = vec![InputModality::Text, InputModality::Image];
    model
}

pub fn gemini_4_neon_model_info() -> ModelInfo {
    let mut model = base_model_info(GEMINI_4_NEON_MODEL_ID);
    model.display_name = "Gemini 4 Neon".to_string();
    model.description = Some("Google Gemini model with a 1M-token context window.".to_string());
    model.default_reasoning_level = Some(ReasoningEffort::High);
    model.supported_reasoning_levels = [
        (
            ReasoningEffort::Low,
            "Fast responses for straightforward tasks",
        ),
        (
            ReasoningEffort::Medium,
            "Balanced reasoning for coding and tool use",
        ),
        (
            ReasoningEffort::High,
            "Deeper reasoning for multi-step tasks",
        ),
        (
            ReasoningEffort::XHigh,
            "Extra reasoning for the most complex tasks",
        ),
    ]
    .into_iter()
    .map(|(effort, description)| ReasoningEffortPreset {
        effort,
        description: description.to_string(),
    })
    .collect();
    model.visibility = ModelVisibility::List;
    model.priority = 51;
    model.supports_reasoning_summary_parameter = false;
    model.default_reasoning_summary = ReasoningSummary::None;
    model.apply_patch_tool_type = Some(ApplyPatchToolType::Freeform);
    model.truncation_policy = TruncationPolicyConfig::tokens(/*limit*/ 10_000);
    model.context_window = Some(1_048_576);
    model.max_context_window = Some(1_048_576);
    model.comp_hash = Some(GEMINI_4_NEON_MODEL_ID.to_string());
    model.input_modalities = vec![InputModality::Text, InputModality::Image];
    model
}

pub(crate) fn retain_trusted_inference_profile_models(models: &mut Vec<ModelInfo>) {
    models.retain(|model| inference_profile_for_model(&model.slug).is_none());
    models.extend([kimi_k3_model_info(), gemini_4_neon_model_info()]);
    models.extend(claude_agent_models());
}

pub fn claude_agent_models() -> [ModelInfo; 3] {
    [
        (
            CLAUDE_AGENT_SONNET_MODEL_ID,
            "Claude Sonnet (Claude Agent)",
            52,
        ),
        (CLAUDE_AGENT_OPUS_MODEL_ID, "Claude Opus (Claude Agent)", 53),
        (CLAUDE_AGENT_FABLE_MODEL_ID, "Fable 5.2 (Claude Agent)", 54),
    ]
    .map(|(slug, name, priority)| {
        let mut model = base_model_info(slug);
        model.display_name = name.to_string();
        model.description = Some(
            if slug == CLAUDE_AGENT_FABLE_MODEL_ID {
                "Uses Claude Code. Usage credits may apply."
            } else {
                "Uses your local Claude Code subscription login."
            }
            .to_string(),
        );
        model.default_reasoning_level = Some(ReasoningEffort::High);
        model.supported_reasoning_levels = [
            (
                ReasoningEffort::Low,
                "Fast responses for straightforward tasks",
            ),
            (
                ReasoningEffort::Medium,
                "Balanced reasoning for coding and tool use",
            ),
            (
                ReasoningEffort::High,
                "Deeper reasoning for multi-step tasks",
            ),
        ]
        .into_iter()
        .map(|(effort, description)| ReasoningEffortPreset {
            effort,
            description: description.to_string(),
        })
        .collect();
        model.visibility = ModelVisibility::List;
        model.priority = priority;
        model.apply_patch_tool_type = Some(ApplyPatchToolType::Freeform);
        model.context_window = Some(1_000_000);
        model.max_context_window = Some(1_000_000);
        model.comp_hash = Some(slug.to_string());
        model.input_modalities = vec![InputModality::Text, InputModality::Image];
        model
    })
}

fn base_model_info(slug: &str) -> ModelInfo {
    ModelInfo {
        slug: slug.to_string(),
        display_name: slug.to_string(),
        description: None,
        default_reasoning_level: None,
        supported_reasoning_levels: Vec::new(),
        shell_type: ConfigShellToolType::UnifiedExec,
        visibility: ModelVisibility::None,
        supported_in_api: true,
        priority: 99,
        additional_speed_tiers: Vec::new(),
        service_tiers: Vec::new(),
        default_service_tier: None,
        available_access_programs: None,
        availability_nux: None,
        upgrade: None,
        model_messages: Some(local_model_messages()),
        include_skills_usage_instructions: false,
        include_plugin_usage_instructions: false,
        include_apps_usage_instructions: false,
        supports_reasoning_summary_parameter: true,
        default_reasoning_summary: ReasoningSummary::Auto,
        support_verbosity: false,
        default_verbosity: None,
        apply_patch_tool_type: None,
        web_search_tool_type: WebSearchToolType::Text,
        web_search_provider: None,
        truncation_policy: TruncationPolicyConfig::bytes(/*limit*/ 10_000),
        supports_image_detail_original: false,
        context_window: Some(272_000),
        max_context_window: Some(272_000),
        auto_compact_token_limit: None,
        comp_hash: None,
        effective_context_window_percent: 95,
        experimental_supported_tools: Vec::new(),
        input_modalities: default_input_modalities(),
        supports_search_tool: false,
        supports_experimental_context: false,
        use_responses_lite: false,
        supports_reasoning_effort_updates: false,
        guardian: None,
        node_repl_auto_review_required: false,
        node_repl_disabled: false,
        auto_review_model_override: None,
        model_specialty: None,
        tool_mode: None,
        multi_agent_version: None,
        multi_agent_reasoning_effort: None,
        multi_agent_tools_in_code_mode: None,
    }
}

fn local_model_messages() -> ModelMessages {
    ModelMessages {
        instructions_template: Some(BASE_INSTRUCTIONS.to_string()),
        ..Default::default()
    }
}

#[cfg(test)]
#[path = "model_info_tests.rs"]
mod tests;
