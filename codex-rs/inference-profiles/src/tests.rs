use super::*;
use pretty_assertions::assert_eq;

#[test]
fn non_profile_model_preserves_the_baseline_provider() -> anyhow::Result<()> {
    let runtime = InferenceProfileRuntime::default();
    let baseline = ModelProviderInfo {
        name: "baseline".to_string(),
        base_url: Some("https://example.test/v1".to_string()),
        ..ModelProviderInfo::default()
    };

    let resolved = runtime.resolve_provider(
        "other-model",
        "custom",
        &baseline,
        /*required_provider*/ None,
    )?;

    assert_eq!(resolved.id, "custom");
    assert_eq!(resolved.info, baseline);
    assert_eq!(resolved.profile, None);
    Ok(())
}

#[tokio::test]
async fn kimi_profile_starts_one_loopback_adapter() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let credential_path = temp.path().join("kimi.env");
    std::fs::write(&credential_path, "API_KEY='test-key'\n")?;
    let runtime = InferenceProfileRuntime::with_kimi_credential_file(credential_path);

    let first = runtime.resolve_provider(
        KIMI_K3_MODEL_ID,
        "openai",
        &ModelProviderInfo::default(),
        Some(KIMI_PROVIDER_ID),
    )?;
    let second = runtime.resolve_provider(
        KIMI_K3_MODEL_ID,
        "openai",
        &ModelProviderInfo::default(),
        /*required_provider*/ None,
    )?;

    assert_eq!(first.id, KIMI_PROVIDER_ID);
    assert_eq!(first.profile, Some(InferenceProfile::KimiK3));
    assert_eq!(first.info.base_url, second.info.base_url);
    assert!(
        first
            .info
            .base_url
            .as_deref()
            .is_some_and(|url| url.starts_with("http://127.0.0.1:"))
    );
    assert_eq!(
        runtime
            .resolve_provider(
                KIMI_K3_MODEL_ID,
                "openai",
                &ModelProviderInfo::default(),
                Some("openai")
            )
            .unwrap_err()
            .to_string(),
        "Model provider `kimi` is not allowed; requirements select `openai`."
    );
    Ok(())
}

#[test]
fn kimi_profile_reports_actionable_missing_credentials() {
    let runtime = InferenceProfileRuntime::with_kimi_credential_file(PathBuf::from(
        "/definitely/missing/.kimi-codex",
    ));

    let error = runtime
        .resolve_provider(
            KIMI_K3_MODEL_ID,
            "openai",
            &ModelProviderInfo::default(),
            /*required_provider*/ None,
        )
        .err()
        .map(|error| error.to_string());

    assert_eq!(
        error.as_deref(),
        Some(
            "Kimi K3 requires a Kimi Open Platform API key. Create ~/.kimi-codex with a non-empty API_KEY=<key> entry."
        )
    );
}

#[tokio::test]
async fn gemini_uses_its_own_credential_and_loopback_endpoint() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let file = temp.path().join("gemini.env");
    let runtime =
        InferenceProfileRuntime::with_credential_file(InferenceProfile::Gemini4Neon, &file);
    let baseline = ModelProviderInfo::default();
    assert!(matches!(
        runtime.resolve_provider(GEMINI_4_NEON_MODEL_ID, "openai", &baseline, Some("openai")),
        Err(InferenceProfileError::RequiredProvider { selected, .. }) if selected == GEMINI_PROVIDER_ID
    ));
    assert!(matches!(
        runtime.resolve_provider(
            GEMINI_4_NEON_MODEL_ID,
            "openai",
            &baseline,
            /*required_provider*/ None
        ),
        Err(InferenceProfileError::MissingGeminiCredential)
    ));
    std::fs::write(&file, "GEMINI_API_KEY=test-key\n")?;
    let first = runtime.resolve_provider(
        GEMINI_4_NEON_MODEL_ID,
        "openai",
        &baseline,
        Some(GEMINI_PROVIDER_ID),
    )?;
    let second = runtime.resolve_provider(
        GEMINI_4_NEON_MODEL_ID,
        "openai",
        &baseline,
        /*required_provider*/ None,
    )?;
    assert_eq!(first.profile, Some(InferenceProfile::Gemini4Neon));
    assert_eq!(first.id, GEMINI_PROVIDER_ID);
    assert_eq!(first.info, second.info);
    assert!(
        first
            .info
            .base_url
            .as_deref()
            .is_some_and(|url| url.starts_with("http://127.0.0.1:"))
    );
    Ok(())
}
