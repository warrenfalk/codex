# Claude Agent provider

Codex can run Claude Sonnet, Claude Opus, and Fable 5.2 using the user's local Claude Code login.
They appear in the picker and can be selected with `-m claude-agent-sonnet`, `-m claude-agent-opus`,
and `-m claude-agent-fable-5-2`. Claude Code resolves the Sonnet and Opus aliases, and the Fable
option selects Fable 5.2 specifically. Claude Code handles usage credits according to the account's
plan and balance.
Codex keeps its conversation, tools, permissions, sandbox, subagents, and local compaction.

## Setup

The Nix packages for both `codex` and the standalone `codex-app-server` and the development shell
supply the same pinned Claude Code, Node.js, and SDK dependencies. Codex reuses the login for the
user running the server. From the checkout, sign in with the pinned executable using
`nix run .#claude-agent-runtime -- auth login`.

Outside Nix, install Claude Code 2.1.248 or later (2.1.321 or later for Fable 5.2) and Node.js 24 or
later on the machine running Codex. Sign in with `claude auth login` and install the SDK dependencies once.

```sh
npm install --prefix ~/.codex/claude-agent @anthropic-ai/claude-agent-sdk@0.3.301 @modelcontextprotocol/sdk@1.32.0
```

`CODEX_CLAUDE_AGENT_SDK_DIR` can select another dependency installation directory.
`CODEX_CLAUDE_PATH` and `CODEX_CLAUDE_NODE_PATH` can select different executables. Outside Nix
packages and the development shell, Codex looks up executables on `PATH` by default. Missing
dependencies or sign-in produce actionable errors.

## Fork updates

1. Check the stable Claude Code release and its compatible Agent SDK versions. Fetch Anthropic's
   `manifest.zst.json` from the release directory at
   `https://downloads.claude.ai/claude-code-releases/<version>/`. Update
   `nix/claude-agent/claude-code.json` with the version and compressed binary checksums for each
   supported system.
2. If the tested pair calls for a newer SDK, replace `VERSION` in
   `nix develop -c npm install --prefix nix/claude-agent --package-lock-only --ignore-scripts --save-exact @anthropic-ai/claude-agent-sdk@VERSION`.
   This updates the exact SDK pin and its lockfile together.
3. Run `nix build --no-link .#claude-agent-runtime .#codex .#codex-app-server`. Check that the packaged runtime
   reports the pinned version, imports both SDK packages, and starts the installed Claude Code
   executable. Run the scoped Claude Agent tool-continuation and compaction test with
   `nix develop -c just test -p codex-core --test all -E 'test(claude_agent_continues_codex_tools_and_uses_codex_compaction)'`.

## Behavior

- Claude Code keeps its subscription login and makes live requests. Codex never imports or copies
  the subscription token. Claude Code project instructions, automatic compaction, and automatic
  memory are disabled for these turns. Claude Code's only built-in tool in Codex is ToolSearch.
  Codex instructions and permissions apply.
- Claude Code discovers namespaced tools on demand with native ToolSearch. Their names identify
  the namespace and operation. Unnamespaced tools are available immediately. Discovery only
  exposes tool definitions, and every discovered tool still runs through Codex's normal dispatch.
- Codex streams text and available reasoning summaries. Function, namespaced, and freeform tools
  keep their Codex identities. The local Claude turn waits until Codex executes the approved calls
  and returns the matching outputs. Images in supported prompts and tool results stay as images
  when supplied inline. Structured output uses the Agent SDK's JSON Schema support.
- Consecutive steps reuse the active Claude session when the model, tool definitions, and history
  prefix match. On restart, history changes, or compaction, Claude can rebuild from Codex's
  retained conversation. Codex's saved thread is authoritative. Claude's private reasoning and
  another provider's opaque compaction state cannot be replayed as Claude history.
- Codex's manual and automatic text compaction stay in control. When Codex compacts immediately
  before switching to Claude, the previous model produces a text summary.
- Claude Sonnet, Opus, and Fable 5.2 use a 1 million token context window by default. Codex
  uses that window for context reporting and automatic compaction, with its usual safety margin.
  A smaller `model_context_window` override still applies.
- With a Claude model selected, the status line and `/status` show the last Claude subscription
  limits available from recent turns. `/status` opens immediately using the cache and links to
  `https://claude.ai/new#settings/usage` for the full account view. Missing Claude figures are
  omitted, and switching back to an OpenAI model restores its account's figures.
- Verification covers a streaming turn, same-process tool continuation, a separate compaction
  request, replay from changed history, and isolation of Claude's tools and credentials.
