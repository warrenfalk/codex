use super::super::MAX_PERMISSION_PATH_BYTES;
use super::super::OMITTED_PERMISSION_PATHS;
use super::super::PermissionsRenderContext;
use crate::ApprovalPromptContext;
use crate::PermissionsInstructions;
use crate::model_messages::permissions::ResolvedApprovalMessages;
use crate::model_messages::permissions::ResolvedPermissionMessages;
use codex_context_fragments::ContextualUserFragment;
use codex_execpolicy::Decision;
use codex_execpolicy::Policy;
use codex_protocol::config_types::ApprovalsReviewer;
use codex_protocol::config_types::SandboxMode;
use codex_protocol::models::PermissionProfile;
use codex_protocol::openai_models::ApprovalMessages;
use codex_protocol::openai_models::PermissionMessages;
use codex_protocol::permissions::FileSystemAccessMode;
use codex_protocol::permissions::FileSystemPath;
use codex_protocol::permissions::FileSystemSandboxEntry;
use codex_protocol::permissions::FileSystemSandboxPolicy;
use codex_protocol::permissions::FileSystemSpecialPath;
use codex_protocol::permissions::NetworkSandboxPolicy;
use codex_protocol::protocol::AskForApproval;
use codex_protocol::protocol::GranularApprovalConfig;
use codex_protocol::protocol::NetworkAccess;
use codex_protocol_test_support::ContentItemTestExt;
use codex_utils_absolute_path::AbsolutePathBuf;
use pretty_assertions::assert_eq;

#[test]
fn profile_instructions_replace_catalog_and_builtin_guidance_including_empty_text() {
    let approvals = ApprovalMessages {
        on_request: Some("Catalog approvals".to_string()),
        on_request_auto_review: Some("Catalog auto-review".to_string()),
        never: Some("Catalog never".to_string()),
        unless_trusted: Some("Catalog untrusted".to_string()),
        request_permissions: Some("Catalog permission request".to_string()),
        auto_review_suffix: Some("Catalog auto-review suffix".to_string()),
        granular: Some(Default::default()),
    };
    let permissions = PermissionMessages {
        danger_full_access: None,
        workspace_write: Some("Catalog filesystem".to_string()),
        read_only: None,
        approved_prefixes: Some("Catalog prefix guidance".to_string()),
        approved_command_prefix_saved: Some("Catalog saved prefix".to_string()),
        writable_root: Some("Catalog root {{ roots }}".to_string()),
        writable_roots: Some("Catalog roots {{ roots }}".to_string()),
        omitted_paths: Some("Catalog omission".to_string()),
        denied_reads: Some("Catalog denials {{ denied_reads }}".to_string()),
    };
    let cwd = AbsolutePathBuf::from_absolute_path(std::env::temp_dir()).unwrap();
    let denied = AbsolutePathBuf::from_absolute_path(cwd.join("blocked")).unwrap();
    let glob = denied.join("**").to_string_lossy().into_owned();
    let profile = PermissionProfile::from_runtime_permissions(
        &FileSystemSandboxPolicy::restricted(vec![
            FileSystemSandboxEntry {
                path: FileSystemPath::Special {
                    value: FileSystemSpecialPath::Root,
                },
                access: FileSystemAccessMode::Read,
                missing_path_behavior: None,
            },
            FileSystemSandboxEntry {
                path: FileSystemPath::Path {
                    path: cwd.clone().into(),
                },
                access: FileSystemAccessMode::Write,
                missing_path_behavior: None,
            },
            FileSystemSandboxEntry {
                path: FileSystemPath::Path {
                    path: denied.clone().into(),
                },
                access: FileSystemAccessMode::Deny,
                missing_path_behavior: None,
            },
            FileSystemSandboxEntry {
                path: FileSystemPath::GlobPattern {
                    pattern: glob.clone(),
                },
                access: FileSystemAccessMode::Deny,
                missing_path_behavior: None,
            },
        ]),
        NetworkSandboxPolicy::Enabled,
    );
    let cwd_display = cwd.display();
    let denied_display = denied.display();
    let mut policy = Policy::empty();
    policy
        .add_prefix_rule(&["git".to_string(), "status".to_string()], Decision::Allow)
        .unwrap();
    for approval_policy in [
        AskForApproval::OnRequest,
        AskForApproval::TrustSandbox,
        AskForApproval::TrustSandboxTimeout,
        AskForApproval::Never,
        AskForApproval::UnlessTrusted,
        AskForApproval::Granular(GranularApprovalConfig {
            sandbox_approval: false,
            rules: true,
            skill_approval: false,
            request_permissions: true,
            mcp_elicitations: false,
        }),
    ] {
        let approval_details = if matches!(approval_policy, AskForApproval::Granular(_)) {
            "\n\nApproval categories enabled: sandbox_approval=false, rules=true, skill_approval=false, request_permissions=true, mcp_elicitations=false."
        } else {
            ""
        };
        for instructions in ["Try inside the sandbox first.", ""] {
            let actual = PermissionsInstructions::from_permission_profile(
                &profile,
                approval_policy,
                ApprovalPromptContext {
                    reviewer: ApprovalsReviewer::AutoReview,
                    messages: ResolvedApprovalMessages::new(Some(&approvals)),
                    permission_messages: ResolvedPermissionMessages::new(Some(&permissions)),
                    profile_instructions: None,
                }
                .with_profile_instructions(instructions),
                &policy,
                &cwd,
                /*paths*/ None,
                /*exec_permission_approvals_enabled*/ true,
                /*request_permissions_tool_enabled*/ true,
            );
            let suffix = if instructions.is_empty() {
                String::new()
            } else {
                format!("\n\n{instructions}")
            };
            assert_eq!(
                actual.body().expect_text(),
                format!(
                    "This permissions block replaces earlier permission guidance for the same scope and remains active until a later block replaces it.\n\n## Active permissions\n`sandbox_mode`: `workspace-write`\n`approval_policy`: `{approval_policy}`\n`approvals_reviewer`: `auto_review`\nNetwork access: enabled.{approval_details}\n\nThe writable root is `{cwd_display}`.\n\n## Denied filesystem reads\n- path `{denied_display}`\n- glob `{glob}`\n\n## Approved command prefixes\n- [\"git\", \"status\"]{suffix}\n"
                ),
            );
        }
    }
}

#[test]
fn custom_guidance_reserves_path_budget_without_losing_remaining_facts() {
    let instructions = "g".repeat(/*n*/ 4_000);
    let roots = vec![
        "/allowed".to_string(),
        format!("/omitted-{}", "x".repeat(MAX_PERMISSION_PATH_BYTES - 1_000)),
    ];
    let denied = vec!["/private".to_string()];
    let actual = PermissionsInstructions::from_resolved(
        PermissionsRenderContext {
            sandbox_mode: SandboxMode::WorkspaceWrite,
            network_access: NetworkAccess::Enabled,
            approval_policy: AskForApproval::OnRequest,
            approved_command_prefixes: &[],
            writable_roots: &roots,
            denied_read_paths: &denied,
            denied_read_globs: &[],
            exec_permission_approvals_enabled: true,
            request_permissions_tool_enabled: true,
        },
        ApprovalPromptContext {
            reviewer: ApprovalsReviewer::AutoReview,
            messages: ResolvedApprovalMessages::new(/*messages*/ None),
            permission_messages: ResolvedPermissionMessages::new(/*messages*/ None),
            profile_instructions: Some(&instructions),
        },
    );
    assert_eq!(
        actual.body().expect_text(),
        format!(
            "This permissions block replaces earlier permission guidance for the same scope and remains active until a later block replaces it.\n\n## Active permissions\n`sandbox_mode`: `workspace-write`\n`approval_policy`: `on-request`\n`approvals_reviewer`: `auto_review`\nNetwork access: enabled.\n\nThe writable root is `/allowed`.\n\n## Denied filesystem reads\n- path `/private`\n\n{instructions}\n{OMITTED_PERMISSION_PATHS}\n"
        ),
    );
}
