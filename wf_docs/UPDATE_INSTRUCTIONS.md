# Manual Replay Instructions

This document describes how to replay the commits in `rust-vX..main` onto a newer
base tag without using `git rebase` during replay. An optional interactive
autosquash may follow the completed update.

It is based on the learnings of several updates since rust-v0.115.0.

## Goal

Reapply a source range onto a new base by:

1. checking each source commit just enough to identify its type and scope
2. replaying it either by cherry-picking with `--no-commit` or by rerunning a recorded `!exec` command or by following `!instruct` command
3. keeping the fast path fast: commit clean replays individually and validate them at checkpoints
4. resolving conflicts and compatibility drift in the smallest possible way when the fast path fails.
5. preserving the right commit message shape for that replay
6. validating the combined behavior at each checkpoint, with immediate probes where required
7. recording separately which commits were replayed and which have validation evidence (ALWAYS preserve any `!exec` or `!instruct` command in the original commit)

This preserves the individual history while avoiding a rebuild for every small
change. A clean application is provisional until its checkpoint passes; it is
not evidence that an intermediate commit was independently tested.

Replay efficiency is a primary goal: this update happens almost every week.
Throughout the replay, record opportunities to make future updates faster,
including observed elapsed time, repeated work, and a concrete change that could
avoid it. Prefer improvements that preserve meaningful validation evidence, such
as reusing proven fixtures and caches, batching compatible checks, and placing
prerequisites before the checkpoints that need them. Present useful findings and
recommended process or instruction changes in the final report. Do not silently
waive checks or count unresolved failures as passes to save time.

The exception is an intentional `[bug test]` / `[bug fix]` pair. A `[bug test]`
commit may be committed with a known failing validation only when the
immediately following `[bug fix]` commit is expected to make that same
validation pass.

The core rule is:

- A source commit is evidence of purpose, not sacred patch text.
- Your default move is still the fast path: try to apply it first.
- If it applies cleanly, inspect the staged diff, commit it, and add its validation obligations to the current checkpoint.
- Only when the replay conflicts, fails validation, or may already be obviated upstream do you slow down and reconstruct the commit's intent against the newer architecture.

## Ground Rules

- Do not use `git rebase` during replay. The optional post-update autosquash below
  is a separate, user-approved step.
- Replay one source commit at a time. Use `git cherry-pick --no-commit` for normal commits.
- Batch validation, not commits. The [checkpoint policy](#checkpoint-policy) takes precedence over per-commit test and formatter scheduling in `AGENTS.md` for this update workflow. It does not waive final tests, lint, formatting, or builds.
- If a source commit message begins with `!exec `, do not cherry-pick it. Verify the working tree is clean, run the exact command after `!exec `, then `git add -A` and commit with the exact same `!exec ...` message.
- Inspect each source commit with `git show` before replaying it, but keep that inspection cheap on the fast path: identify whether it is a normal commit, `!exec`, or `!instruct`, and what area it touches.
- For a normal commit, attempt the cherry-pick first. If it applies cleanly, use the checkpoint fast path. After its checkpoint passes, assume the commit is still needed and the old implementation is acceptable on the new base. Do not do extra archaeology just to prove that again.
- None of our replayed commits should add new build warnings. Treat any new warning like an error: find the source commit that introduced it, fix it in that commit's replay, and do not move on while the warning remains.
- Treat commit subjects beginning with `[bug test]` and `[bug fix]` as an intentional probe/fix pair for a branch-local bug. Replay the `[bug test]` first and run its targeted validation before replaying the matching `[bug fix]`. Keep the `[bug fix]` only if the test still fails on the newer base without it.
- Escalate to intent-level analysis only when one of these is true:
  - the cherry-pick conflicts
  - the replay validates incorrectly
  - you have reason to believe upstream already obviated the commit
- When you do need intent-level analysis, see if the commit adds a document to `wf_features`. If so, treat this as the commit's purpose. Otherwise treat the original patch as the old realization of the commit's purpose on the old base. Your job is to remake that purpose on the new base, not to preserve the exact old patch shape.
- Check that the commit message still matches what the replayed commit is accomplishing. Adjust the message if the replay required meaningful compatibility work or if the old wording no longer describes the new implementation accurately.
- If the replay required extra compatibility work for the new base, add this to the commit message.
- When the newer base has already implemented the same feature or workflow, prefer the upstream name, abstraction, and call pattern over preserving an older local variant in parallel.
- If our branch adds capabilities beyond upstream's version of the feature, graft those capabilities onto the upstream model with the smallest viable change.
- You may skip a source commit only when the newer base has genuinely obviated that commit's intent. "The old patch no longer applies cleanly" is not enough. "An earlier validation failed for a different reason before we reached the condition this commit fixes" is also not enough. In that case, fix and commit the earlier failure first, rerun the deciding validation, and only then decide whether the original commit is still needed.
- Preserve both the upstream path and the older local path only when the branch-only behavior cannot be incorporated cleanly into the upstream model without disproportionate churn or a real regression. If you keep both, say why in the replay note.
- Resolve conflicts by intent, not by mechanically forcing the old patch onto the new base. Read what the source commit was trying to accomplish, read the newer upstream code around the conflict, and then re-apply that behavior in the newer structure. For example, if upstream has replaced an older direct constructor call with a newer builder or helper flow, preserve that newer flow and thread the branch-specific behavior through it instead of reintroducing the old call pattern.
- When one replayed commit teaches you about an upstream refactor, assume nearby commits may hit the same drift. Record recurring patterns in the replay ledger and reuse them instead of rediscovering them commit by commit. Common recurring patterns include test modules being reorganized, constructor/call flows being replaced by newer abstractions, and code or assets moving between modules, crates, or directories.
- For this manual replay/update workflow, do not run repo-level maintenance or validation steps from `AGENTS.md` such as `just argument-comment-lint`, `just bazel-lock-update`, `just bazel-lock-check`, `just bazel-test`, or ad hoc `bazel build` / `bazel test` commands unless the source commit itself is explicitly being replayed via `!exec`.
- Prefer small compatibility fixes that preserve the original intent and avoid cascading churn into later commits.
- Keep `git show` and `git commit` as separate commands when approval boundaries matter.
- Avoid all nested shell command chains unless they are clearly worth it.

## Setup

- Find the most recent tag in our history that matches `rust-*`, e.g. `rust-v0.115.0`. This is our current version.
- Before beginning, tag the current commit replacing `rust-` with `wf-` eg: `wf-v0.115.0`.
- Ask GitHub for the latest Codex release tag:

  ```bash
  curl -fsSL https://api.github.com/repos/openai/codex/releases/latest | jq -r .tag_name
  ```

  The returned `rust-v*` tag, for example `rust-v0.116.0`, is the new version.
- Fetch the latest from `upstream` with `git fetch upstream`.
- Make sure the new-version tag and its target commit are present locally. The
  commit pointed to by the latest release tag is not always reachable from a
  fetched branch, so a normal `git fetch upstream` may not bring it in:

  ```bash
  git fetch upstream tag rust-v0.116.0
  ```

Before switching away from the source branch, preserve the maintained logging
helper in ignored storage so it remains available before its own replay:

```bash
mkdir -p personal/replay-tools
cp scripts/replay.py personal/replay-tools/replay.py
cp scripts/replay_resources.py personal/replay-tools/replay_resources.py
```

Capture the queue using the saved source tip, not a branch that might move during
the update. Replace these example versions with the actual old and new tags:

```bash
python3 personal/replay-tools/replay.py init \
  --state-dir personal/replay-v0.116.0 \
  --base rust-v0.115.0 --source wf-v0.115.0 --target rust-v0.116.0
```

This records resolved commit IDs and source messages in `queue.json`. Keep that
file immutable; record replay decisions and validation separately in the ledger.
The helper does not switch branches, apply patches, or make keep/skip decisions.

### Keep the active replay in the provided checkout

Perform the replay and its commits in the checkout/worktree where the user
started the update. Its workspace and Git metadata permissions may be configured
specifically for this task. Another worktree does not automatically inherit
that access.

Preserve the original revision with the required `wf-*` tag, capture the source
queue, and save the current instructions and logging helper before switching
branches. The original working directory does not need to remain unchanged.

If the original revision needs to remain checked out, place that revision in
an additional detached worktree and continue the active replay in the provided
checkout. Additional worktrees may also be used for upstream comparisons.

Do not create another worktree for the active replay merely to preserve the
starting checkout. If Git unexpectedly requires escalation, check the active
worktree and its resolved Git metadata path before repeatedly requesting
broader permissions.

Start from the new base (replace `116` below with the new target version):

```bash
git switch -c manual-replay-v0.116.0 rust-v0.116.0
```

List the source commits you intend to replay:

```bash
git log --reverse --oneline rust-v0.115.0..wf-v0.115.0
```

Track progress in a durable replay ledger under ignored `personal/`, for example
`personal/update-rust-v0.116.0-ledger.md`. Do not rely only on a scratch buffer.
Treat the captured `git log --reverse --oneline <old-base>..<saved-source-tip>` output as a fixed
replay queue. Generate queue entries from Git instead of transcribing them.
Record:

- source SHA, replay SHA, and status (pending, replayed, or skipped with a reason)
- validation state separately: deferred to a named checkpoint, passed individually, passed at a checkpoint, expected bug-probe failure, or a classified failure
- each checkpoint's source entries, replay tip, required checks, actual results, and any owning fixup commits
- each validation attempt's exact command and working directory
- elapsed time, command exit status, result summary, and complete log path
- replay note / known deviation
- recurring upstream drift to remember for later commits

Record shared validation configuration once: toolchain/dev shell, Cargo target
and target directory, profile, feature flags, and relevant environment variables.
Reference that configuration from each attempt and record any deviations.

Save complete stdout and stderr for every formatter, test, and build attempt to
a distinct log file, for example
`personal/replay-v0.116.0/logs/<source-sha>-<check>-<attempt>.log`. Preserve earlier
attempts. Capture elapsed time and exit status mechanically; if using `tee`,
preserve the wrapped command's exit status rather than reporting `tee`'s status.
Use the maintained helper instead of creating a new release-specific logger:

```bash
nix develop -c python3 personal/replay-tools/replay.py run \
  --state-dir personal/replay-v0.116.0 --label checkpoint-tui \
  -- just test -p codex-tui
python3 personal/replay-tools/replay.py report personal/replay-v0.116.0
```

The logger runs literal argument vectors, preserves the command's exit status,
and saves a durable start record before launching it. Every attempt has separate
JSON metadata and complete output under `logs/`; an unfinished record is not a
pass. Put the logger inside the selected dev shell/test launcher when recording
its effective environment. Keep compatibility explanations, checkpoint coverage,
and keep/skip decisions explicit in the ledger; exit status alone cannot establish them.

For heavy test/build commands use the helper's `run --heavy` mode; see
[resource safeguards](UPDATE_TEST_ENVIRONMENT.md#heavy-command-resource-safeguards).
This serializes guarded commands within this replay and records machine-adaptive
compiler limits and disk headroom. Keep the helper inside the selected shell or
fixture. Exact `!exec` commands must remain literal: use normal logging for those
and apply resource settings outside the recorded command only when compatible
with its required behavior. Follow the
[test preparation sequence](UPDATE_TEST_ENVIRONMENT.md#prepare-tests-without-redundant-builds)
before compiling a broad preliminary helper set.

`report` also accepts an older `attempts.jsonl`. It separates summed command time
from overlapping wall time and lists long attempts. Review this at checkpoints
when compilation or environment repair dominates; do not rerun commands to
collect timing data already in the logs.

Return concise diagnostics to the session: exit status, test summary when
applicable, relevant error or warning lines, and the log path. Read the saved log
when more detail is needed instead of rerunning a command to recover truncated
output. Update the ledger after each attempt and replay decision.

After any interruption, long conflict, or checkpoint, audit the
ledger against the fixed queue before continuing. Do not rely on memory or the
latest replayed commit subject to decide what is next. Similar TUI or protocol
commit subjects are especially easy to skip accidentally.

An audit must account for deferred validation as well as pending replay entries.
Verify source entries against the captured IDs, replay ancestry/order, and
checkpoint coverage. Never infer completion merely because every patch was applied.

Before spending time on the first commit, note any environment-only failures you already know about, such as:

- repo-level lint commands that currently fail because Bazel crashes during startup
- tests that are known to fail on this machine because `/bin/bash` or other expected host paths are absent

Record their commands, error signatures, and log paths once in the replay ledger
using the [failure-classification rules](#6-validate-the-replayed-commit). Reuse
that evidence while the relevant environment is unchanged; do not treat a known
limitation as a blanket explanation for a different failure.

If you are working in a sandboxed worktree, check early whether the `.git` metadata for this worktree is writable from your environment and whether commit hooks will run successfully. It is better to discover any needed escalation or `--no-verify` exception before the final commit than at the very end of a validated replay.

## Preflight and cache reuse

Follow [Update test environment](UPDATE_TEST_ENVIRONMENT.md) before behavioral
validation and whenever the toolchain or launcher changes. Reuse the known shell
fixture and baseline setup, then verify them with small representative checks.
Do not use an entire workspace suite to discover missing tools or a broken runner.

- Record the toolchain, Cargo profile, package selection, features, target paths,
  native dependencies, and relevant environment once. Keep them stable within a
  checkpoint; change the test filter when narrowing a failure. A stable package
  set avoids repeatedly changing Cargo's unified features. Broaden it deliberately
  when the next checkpoint needs more coverage, not for every test invocation.
- Retain the Cargo target and rooted native/V8 inputs across attempts when their
  configuration remains valid. Keep upstream comparison targets separate. Do not
  delete the whole target or alternate profiles as a routine troubleshooting step.
  Remove replay-specific build caches after final validation as described in
  [After finishing](#after-finishing).
- Prefer an already warm affected-package graph for intermediate checkpoints.
  Schedule the complete workspace test build after the last planned Rust source
  or test-fixture change, then keep that graph warm for the unfiltered suite and
  focused reruns. Run deciding probes and checkpoints when required by the queue.
  In v0.172.0, preparing and running the first full-graph checkpoint took
  26.6 minutes, with 48 seconds of test execution. A later one-file test change
  took another eight minutes to validate.
- Use the persistent `codex-rs/target` directory by default, or the user's chosen
  persistent `CARGO_TARGET_DIR`. Do not recreate an old `/tmp` symlink or override
  that choice from a previous replay's launcher. Temporary paths in historical
  logs are evidence of that run, not requirements for the next one. Follow the
  [target and fixture storage checks](UPDATE_TEST_ENVIRONMENT.md#cargo-target-and-fixture-storage)
  after changing locations.
- Check free disk and available RAM before expensive commands. Choose Cargo/Nix
  concurrency from observed compiler memory use early; do not retain a temporary
  two-job limit for the entire update after resource pressure has passed. Recheck
  headroom at checkpoints. Estimate additional space from a comparable build
  before broadening the graph. The first v0.172.0 full-graph checkpoint consumed
  about 131 GiB, and its frontend Nix build used about 20 GiB at the lowest
  observed free-space point. When more room is needed, resolve the selected
  target path and verify that no process is using it. Reclaim stale incremental
  directories from completed checkpoints while keeping compiled binaries,
  dependency artifacts, and the current graph's incremental data. Use
  `personal/cleanup-target-incremental` if available and scoped to the intended
  cache. Record the space reclaimed before starting the next build.
- Serialize Cargo commands sharing a target directory. Parallelize independent
  reads and analysis while builds run. Use separate targets and a resource budget
  for genuinely concurrent builds; duplicate cold builds can erase the benefit.
- Reuse one invocation for independent metadata reads and cheap checks. Automate
  mechanical logging and queue inspection; keep conflict resolution, warning
  classification, snapshot acceptance, and obsolescence decisions explicit.

Two to three hours is a planning target for a routine update with usable caches,
not a deadline that permits dropping validation. The v0.155.1 replay took about
12 hours, with 124 `just test` invocations and over five hours of recorded test
compilation. Reducing rebuilds matters more than reducing the number of fast test
cases. Report actual timing and unresolved failures at the end.

## Checkpoint policy

Start a named checkpoint from a recorded replay tip. Accumulate up to eight
consecutive code-bearing replays in the same area, or stop sooner at a subsystem
boundary. Docs-only commits need only a diff check and do not force a Rust build.
Keep the source order and one commit per replay. A mechanical adaptation to a
known upstream rename or fixture shape may join the batch if its intent is clear.

Close the pending checkpoint before a bug-test/fix pair, a keep/skip decision
that requires an experiment, or a compatibility change whose behavior is
uncertain. Validate meaningful changes to API contracts, lifecycle behavior, or
security boundaries during conflict resolution immediately. A `!instruct` or
`!exec` with an explicit validation requirement remains authoritative; do not
batch away the observation that decides whether its change is needed.

At each checkpoint:

1. Inspect the combined diff and audit its source entries and validation obligations.
2. Regenerate affected artifacts and run `just fmt` once if code changed. Keep
   source and generated changes attributable to their owning replay commits.
   Commit those corrections before testing so the recorded tip identifies the
   tested tree. Split corrections by owner when several replays need fixups.
3. Run the union of required focused tests in as few invocations as practical,
   including existing behavior affected by the batch. Record the tested tip,
   configuration, test counts, warnings, and complete logs.
4. If a check fails, stop adding unrelated replays. Narrow the filter without
   changing build configuration. Use the previous checkpoint and individual
   commit boundaries to locate the cause, in a separate worktree if needed.
5. Correct uncommitted changes in place. For an already committed fork change,
   add a `fixup!` targeting its owning replay commit, including generated or
   formatting corrections. Do not rebase or autosquash during replay. Preserve
   adjacency of bug-test/fix pairs; put later fixups after the pair.
6. Rerun the affected checkpoint checks after behavioral fixes and record the
   outcome. Do not rerun tests solely because `fix` or `fmt` changed formatting.
   A classified failure remains a failure, not a passed checkpoint. Carry its
   evidence and affected validation gap forward explicitly; no obligation may
   disappear from the ledger.

If the last checkpoint already covers the final targeted tree, reuse that
evidence rather than repeating it. The final full suite and Cargo-then-Nix build
sequence are still required.

### Nix build checkpoints

Group adjacent packaging prerequisites for validation while retaining their
individual commits. Use evaluation, dependency fetches, version checks, or a
specific derivation to answer narrow questions where sufficient. These checks
do not establish that the package builds.

Normally defer the complete package build to the final gate. Run an intermediate
full build only when needed to resolve a concrete build question or an explicit
source instruction. Do not repeat a successful full build after every packaging
edit. Record packaging coverage as deferred until the relevant full build passes.
When a probe fails before reaching the condition under investigation, resolve
that prerequisite and rerun the deciding probe before keeping or skipping the
dependent patch. A final Cargo workspace build must still precede the final root
Nix build, even if an intermediate Nix build succeeded.

## Per-Commit Workflow

For each source commit `<sha>`:

### 1. Inspect the source commit

```bash
git show --stat --summary --format=medium <sha>
```

On the fast path, read only enough to answer:

- is this a normal commit, `!exec`, or `!instruct`?
- what subsystem does it touch?
- what validation will probably be needed if it replays cleanly?

Do a deeper read only if the replay later conflicts, fails validation, or might be obsolete upstream.

When you do need the deeper read, answer:

- what behavior is this trying to enable or protect?
- is it introducing API shape, tests, docs, generated schema, or only wiring?
- what parts are likely to conflict with the newer base?
- has the newer base already implemented most of this under a different name, flag, API, or orchestration model?

For a normal source commit, you do not need to pre-solve the whole replay before trying it. If the message type is clear and the target area is understood, attempt the cherry-pick.

If the source commit message begins with `!exec `, extract the command first and replay that commit by rerunning the command instead of cherry-picking its diff.

If the source commit begins with `!instruct`, use the instructions that follow as an addendum to this document

### 2. Replay the change

If the source commit subject begins with `[bug test]`, treat it as a bug probe:

1. Cherry-pick the test commit with `--no-commit`.
2. Run the narrow validation that exercises the new test before applying the paired `[bug fix]`.
3. If the validation passes on the newer base, upstream has already fixed the bug or made it irrelevant. Keep the `[bug test]` only if it still adds useful, non-duplicated coverage. Otherwise discard the staged test changes too. In both cases, skip the paired `[bug fix]` and record the upstream-obviated decision in the replay ledger.
4. If the validation fails for the expected bug, commit the `[bug test]` with that expected failure recorded, then replay the matching `[bug fix]` immediately afterward and validate that the same command now passes.
5. If the validation fails for an unrelated compile error, fixture drift, or changed test harness, fix that replay drift first. Do not decide whether to keep the `[bug fix]` until the `[bug test]` is actually probing the intended behavior. If the test harness itself moved forward, adapt the probe to the current helper or stack model instead of preserving the old harness shape.

Do not replay a `[bug fix]` before proving that its paired `[bug test]` still
fails on the new base. When the pair is still needed, keep the two commits
adjacent and keep their `[bug test]` / `[bug fix]` prefixes intact so future
updates can repeat the same decision.

For any other normal source commit:

```bash
git cherry-pick --no-commit <sha>
```

If the cherry-pick applies cleanly, inspect and commit it, then add its checks to
the current checkpoint. Use immediate validation at the boundaries defined above.

If there are conflicts:

- inspect the surrounding code, not just the marker block
- preserve both the source intent and the newer-base abstractions
- prefer the newer upstream call patterns when they already subsume the older approach
- if upstream already covers the feature, align to upstream first and then re-add only the branch-specific behavior that is still missing
- keep high-conflict files as stable as possible

When a conflict is large, do not reason only inside the conflict markers. Compare the file directly from both sides:

```bash
git show HEAD:<path>
git show <sha> -- <path>
```

That is usually faster than reading a giant mixed conflict block, especially in high-drift files.

If a conflict touches source plus generated artifacts, resolve the source intent first and then reconcile generated files afterward.

For schema-bearing changes, fix the Rust/API source first and then run the
repo generator that owns the output. Do not hand-edit generated schemas or
TypeScript fixtures except as a temporary diagnostic step. Common commands are
`just write-config-schema` for config TOML shape changes and
`just write-app-server-schema` for app-server protocol shape changes.

For a source commit whose message begins with `!exec `:

```bash
git status --short
<exact command after !exec >
```

`git status --short` must be empty before you run the command.

### 3. Check the staged tree carefully

Useful commands:

```bash
git status --short
git diff --cached --stat
git diff --cached -- <path>
```

Look for replay-specific holes that are easy to miss:

- new protocol fields that now require extra callers
- new enum variants or CLI subcommands that must be added to fork-local exhaustive maps
- tests that compile only if new enum imports or helper modules are also present
- stale snapshots or generated schema files that no longer match source changes
- snapshot files that introduce or preserve `assertion_line:` header metadata; treat that line as unstable noise and do not commit it forward
- assertions that accidentally depend on the live shell environment instead of controlled test data

When a snapshot test fails, do not "fix" it by accepting a `.snap.new` whose meaningful change is only `assertion_line:`. Review the rendered snapshot body first. If the body change is intentional, keep the body change while preserving the snapshot header policy: remove `assertion_line:` from a newly added snapshot before staging it, do not add `assertion_line:` to an existing snapshot that does not already have it, and do not change or remove an existing `assertion_line:` line unless the user explicitly asked for snapshot-header cleanup. If the diff is only `assertion_line:`, discard the snapshot change entirely instead of perpetuating later merge conflicts.

When generated snapshot bodies conflict, retain the target base's bodies as
the starting point and generate proposals from the merged code using warm test
binaries and the smallest relevant test filter. Review the exact rendered
changes and accept only those that match the replayed behavior. Rerun the
selection with ordinary snapshot assertions after accepting the proposals.

### 4. Make the smallest compatibility fixes

When the new base differs from the source branch, prefer localized fixes over broad rewrites.

On high-drift files, preserve the newer base architecture and graft the replayed behavior onto it. Do not resurrect older constructor shapes, helper layouts, or call patterns if the new base already has a cleaner abstraction that covers the same behavior.

When upstream adds a new API enum variant or CLI subcommand, search for
fork-local exhaustive matches that classify those variants. Common examples are
helpers that map subcommands to user-facing names, decide which root flags are
allowed for each subcommand, convert protocol enums into UI labels, or render
all known `ThreadItem` variants. Add the new arm deliberately instead of using a
wildcard. A focused test can pass while the final workspace build still catches
one of these missing arms.

When the newer base has already subsumed the source feature, use this decision order:

1. keep the upstream shape and drop the older local duplicate
2. if the branch had extra capability, add only that incremental behavior on top of upstream
3. preserve both paths only when there is a concrete branch-only requirement that does not fit the upstream model cleanly

For example, if upstream renamed a connected-mode flag from `--connect` to `--remote`, replay the branch's remote-session behavior onto `--remote` unless there is a strong reason to keep both spellings.

Good examples from the `v0.116.0` replay:

- adding a newly required `execution_context: None` to an older `TurnStartParams` caller
- keeping both newer and incoming fixture fields in `SessionConfiguration` test setup
- importing a newly referenced enum in a test module
- adjusting a test helper to use controlled input instead of `std::env::vars()`

Bad pattern:

- “cleaning up” surrounding code that is unrelated to the replayed commit

When deciding whether a source commit can be dropped entirely, use a stricter standard:

1. identify the commit's actual intent
2. confirm that the newer base already provides that behavior, or makes it unnecessary
3. confirm that no branch-only behavior still needs to be reintroduced
4. if an unrelated failure currently blocks the deciding validation, fix that first and then re-check before skipping the original commit

Examples:

- A vendoring-hash `!instruct` commit is not obviated just because `nix build` currently fails earlier on a missing prerequisite package. Fix the prerequisite failure first, commit that fix, and only then decide whether the vendoring-hash issue still exists upstream.
- A connected-TUI replay commit may be obviated if upstream already implemented the same reconnect behavior, but only after you verify that the branch did not also add an extra cwd override or test expectation that upstream still lacks.

If the replayed commit changes generated outputs or vendored fixtures, regenerate them early rather than debugging stale failures first. Typical examples include:

- JSON or TypeScript schema output
- OpenRPC fixtures
- snapshot files whose rendered output legitimately changed

### 5. Format at the checkpoint

Run from the repo root through the flake dev shell:

```bash
nix develop -c just fmt
```

Do this once after the checkpoint's edits, and at finalization. A clean,
already-formatted cherry-pick does not need its own full formatter invocation.
An immediate-validation replay can form a checkpoint by itself.

The flake dev shell provides the formatter dependencies and sets `UV_CACHE_DIR`
to a writable workspace-local cache. It also provides `dotslash`, which `just
fmt` uses to run the repo's `tools/buildifier` wrapper for Bazel/Starlark files.
That formatter pass is not a Bazel build, test, lockfile, or
dependency-maintenance step. Do not compensate for formatter problems by running
Bazel maintenance commands; those are still out of scope unless the source
commit itself is an explicit `!exec` replay of one of those commands.

Review formatter diffs before staging. If the formatter rewrites unrelated
notebooks, generated SDK files, or the root `justfile`, revert that churn unless
the replayed commit specifically owns those files.

### 6. Validate the replayed commit

Schedule validation using the checkpoint policy. Preserve the immediate
failing-probe-then-passing-fix sequence for `[bug test]` / `[bug fix]` pairs.
Use `just test`, not direct `cargo test`, for Rust tests so the repo's runner and
defaults remain in effect.

Choose the narrowest validation that covers both the feature and existing
behavior it affects. For example, an event-subscription change needs relevant
existing websocket/subscription tests, not only tests named after the new
feature. Use the source commit's `Validation:` notes as a starting point, but
verify that the test names and crate locations are still current and that the
intended tests actually execute. A successful exit with zero relevant tests
executed is not behavioral validation.

Read the compiler output, not only the exit status. Pre-existing warnings from the upstream base can remain, but a replayed commit must not introduce any new warnings in touched crates. If a validation command emits a new warning, treat that command as failed and fix it in the owning replay or a targeted fixup before advancing the checkpoint.

Examples:

- TUI-only changes:

```bash
just test -p codex-tui
```

- protocol changes:

```bash
just test -p codex-app-server-protocol
```

- app-server turn handling:

```bash
just test -p codex-app-server turn_start
```

- core execution-environment changes:

```bash
just test -p codex-core execution_context
```

- pure docs-only changes with no code, schema, snapshot, or generated artifact updates:

No Cargo validation is required.

- docs that accompany replayed code behavior:

Use the validation for the code change. Do not add an extra `cargo build` just because docs were updated in the same replayed commit.

- flake or Nix-related changes that do not modify the repo-root package build logic, vendoring, source patching, or other behavior that `nix build` is meant to prove:

```bash
cargo build
```

- changes to the relevant Nix packaging sections of `flake.nix`, `codex-rs/default.nix`, vendoring hashes, source patching, or other inputs that specifically affect whether repo-root `nix build` succeeds:

```bash
nix build
```

Schedule packaging validation according to [Nix build checkpoints](#nix-build-checkpoints).
The examples above select coverage, not a new full build after each commit.

If the broader targeted test fails on one obvious snapshot or one focused test case, switch to the narrowest reproducer until you have fixed that problem, then rerun the broader target once at the end. Do not keep paying the cost of a full crate test loop while debugging a single snapshot body.

When narrowing, change only the test filter where possible. Preserve package
selection, feature flags (including default-feature settings), profile, target
and target directory, toolchain/dev shell, and relevant environment. For example:

```bash
just test -p codex-v8-poc --features sandbox
just test -p codex-v8-poc --features sandbox sandbox_feature_matches_linked_v8
```

If another setting must change, record why and treat it as a different validation
configuration. Even changing package selection can change Cargo's unified feature
set. A pass in the narrower configuration does not replace rerunning the original
broader target with its original configuration.

Before investigating a failure outside the current replay's behavior, check the
remaining fixed queue for a fix that plausibly addresses the same signature. If
one exists, record the exact failing check, signature, log, suspected owning
commit, and validation obligation. Defer that check to the queued fix instead of
starting an expensive upstream comparison immediately. Continue independent
validation for the current feature and carry the deferred check as an explicit
open gap.

At a queued regression/fix pair, preserve the required unfixed regression probe
before applying the fix. Where practical, include the deferred cases in that
same probe and rerun the identical command after the fix, under the same
configuration. If failures remain, investigate and classify them normally. A
suspected fix is not evidence that the deferred checks passed or failed upstream.

If the later fix resolves the earlier failures, recommend moving the prerequisite
ahead of the earliest checkpoint that needs it for future replays. Move an
intentional regression test and its fix together, preserving test-first adjacency.
Report the evidence and proposed ordering at the end; do not silently reorder the
captured queue or rewrite history during the current replay.

Classify failures from evidence, not from an assumption that an unfamiliar test
must be broken upstream:

- **Upstream baseline:** the same failing test/check and failure signature
  reproduce on the target upstream base under equivalent validation configuration.
- **Earlier replay failure:** the failure reproduces before the current replayed
  commit. This alone does not establish that it exists on the upstream base.
- **Environment-blocked:** a concrete toolchain, loader, filesystem, or dependency
  failure prevents the check from running. Record the diagnostic and any required
  remedy; this is not evidence that the feature works or that upstream is broken.
- **Unresolved:** the cause has not been established. Record the open question
  rather than relabeling it as baseline.

For comparisons, record the tested SHAs, exact commands/configurations, failure
signatures, and log paths in the ledger. Run only the targeted comparison needed
to establish the cause, not a full baseline suite before every commit. Use a
separate worktree if another checkout is needed; preserve the active replay.
Keep remaining validation gaps explicit. A classified failure is not a passing
check, and an unrelated blocker is not evidence that a feature is obsolete.

Build and verify the upstream helper binaries and resource layout before relying
on a baseline comparison. Inspect successful-test output for capability probes
or early returns. Match failure signatures, not just exit codes; missing helpers
must not produce a false pass or an unrelated crash. After changing a launcher,
prove it with the affected focused tests before starting another full suite.

Do not run repo-level lint, Bazel, or lock-maintenance steps from `AGENTS.md`, such as
`just argument-comment-lint`, `just bazel-lock-update`, `just bazel-lock-check`, `just bazel-test`, or ad hoc `bazel build` / `bazel test`, as part of this manual replay/update workflow. They are intentionally out of scope for replay validation unless the source commit itself is an explicit `!exec` replay of one of those commands.

### 7. Commit the replayed change

For a replayed `!exec ` commit:

```bash
git add -A
git commit -m '!exec <exact command>'
```

Keep the message exactly aligned with the source commit so the regeneration step is explicit.

For a normal replayed commit, use a subject that states the user-facing or architectural purpose.

Good:

- `connected tui: preserve local execution context in remote turns`
- `docs: snapshot connected TUI capabilities and gaps`

Avoid subjects that just restate the source branch shorthand:

- `STASH wf_docs/CURRENT_STATE_CONNECTED_TUI.md`
- `fix tests`
- `wire new field`

When the replay needed meaningful compatibility work, add a body like:

```text
Replay note: v0.116.0 needed small compatibility follow-ups in ...
```

When the replay decision or compatibility work depended on a specific command succeeding, add a `Validation:` line with the exact command you ran. This is especially useful for:

- commits you kept or skipped because upstream had or had not already obviated the change
- `!instruct` follow-ups that depended on a specific `cargo build` or `nix build` result
- replays whose compatibility fixes were guided by one targeted test
- `[bug test]` / `[bug fix]` pairs where the test result decided whether the local fix was still needed

Examples:

```text
Replay note: v0.120.0 already had the newer app-server session builder, so this replay only threaded the branch-specific cwd override through the upstream path.
Validation: just test -p codex-tui connected_app_server
```

```text
Replay note: v0.120.0 still needed the local Nix prerequisite fix before the vendoring-hash check could be evaluated.
Validation: XDG_CACHE_HOME="$PWD/.cache" nix build
```

For pure docs-only commits, you may omit `Validation:` entirely or say so explicitly:

```text
Validation: not run (docs-only change)
```

For a kept `[bug test]` commit whose expected validation fails before the
paired fix, make that explicit instead of pretending the commit is healthy by
itself:

```text
Validation: just test -p codex-app-server-protocol thread_rollback_drops_user_boundaries_inside_explicit_turn
Expected failure: this bug probe fails without the paired [bug fix] commit.
```

The paired `[bug fix]` commit must include a `Validation:` line showing that
the same command now passes. If the `[bug test]` passes before the fix, skip the
`[bug fix]` and record that decision in the replay ledger.

For a batched normal replay, record `Validation: deferred to checkpoint <name>`
in its message or ledger; never claim a future command has passed. After the
checkpoint, attach its actual evidence to all covered entries in the ledger.
Do not rewrite commits merely to replace their deferred-validation note.

For `[bug test]` / `[bug fix]` pairs, validate the pair immediately: do not advance
to unrelated replay work with a failing `[bug test]` lacking its passing fix.

## What To Validate First

Use the changed area to choose the first test:

- `codex-rs/tui`: `just test -p codex-tui`
- `codex-rs/app-server-protocol`: `just test -p codex-app-server-protocol`
- `codex-rs/app-server`: `just test -p codex-app-server <targeted test>`
- `codex-rs/core`: `just test -p codex-core <targeted test>`
- pure docs-only changes: no Cargo validation required
- Nix-related changes outside the repo-root package build path: `cargo build`
- changes to the Nix packaging/build path itself: `nix build` and expect it to take a while

Accumulate the coverage required by `AGENTS.md` at checkpoints rather than after
every commit. After the entire replay is complete and focused validation passes
(or remaining failures have explicit classifications and evidence), run the complete Rust
workspace suite with `just test`. An update performed under this guide includes
authorization for that final full-suite run; do not ask for separate approval,
even if `AGENTS.md` normally requires it. Use the default features unless broader
feature coverage is specifically needed. Do not run a full workspace suite after
every commit by default.

## Lessons From The `v0.116.0` Replay

### 1. The source diff is not enough

Several commits replayed cleanly but still failed later because the newer base had evolved callers, fixtures, or test modules around the same APIs.

Always check nearby callers and test scaffolding, not only the staged diff.

### 2. Environment-sensitive tests need controlled inputs

One replayed execution-context test failed because the original test asserted against a map created from the real process environment. On the replay target, that environment was much larger than the test expected.

If a test is about merge or override behavior, feed it a controlled variable set instead of relying on `std::env::vars()`.

### 3. App-server and protocol changes often need multiple targeted tests

A single connected-TUI commit ended up needing:

- `codex-app-server-protocol`
- `codex-core execution_context`
- `codex-app-server turn_start`
- `codex-tui connected_app_server`

That was the right tradeoff because it caught integration drift early without requiring a full workspace suite after every replayed commit.

### 4. Long cargo runs can look stuck when they are not

Repeatedly restarting Cargo while `rustc` is still compiling `codex-core` wastes time.

Do not kill Rust commands or start competing commands against the same target.
Inspect activity while waiting:

```bash
ps -ef | rg '[r]ustc --crate-name codex_core|[c]argo test|[c]argo build'
```

If `rustc` is active and burning CPU, wait.

### 5. Generated files should stay coupled to source intent

Protocol commits often updated:

- Rust protocol types
- JSON schemas
- TypeScript schema output
- README examples

If the source commit was changing API shape, keep those generated artifacts with
the owning replay or its targeted fixup instead of an unrelated cleanup commit.

### 6. Keep compatibility fixes local to the replayed commit

Do not postpone obvious replay breakage to an unrelated later commit.

If a replayed commit introduces a field, request type, or behavior that breaks immediately on the new base, fix that in the replayed commit so the history still explains itself.

### 7. Keep an explicit replay queue

Do not infer “what is next” from memory or recent history once the replay is underway.

Use the captured `git log --reverse --oneline <old-base>..<saved-source-tip>` output as the source
of truth, and keep the durable ledger described in Setup. This saves time after
interruptions and makes it obvious whether the replay is actually complete.

### 8. Compare sides directly when conflicts get large

For a large or high-drift conflict, use:

```bash
git show HEAD:<path>
git show <sha> -- <path>
```

This is usually faster than reading a huge mixed conflict block, and it helps separate:

- what the new base already changed
- what the source commit actually meant to add

Do not stop there. After you understand both sides, re-apply the source commit's intent in the new upstream structure instead of trying to preserve the old patch shape byte-for-byte.

### 9. UI replay churn often shows up as snapshot updates

When a replayed TUI or UI-adjacent commit fails only on a snapshot, that often means the code is already correct and the base simply renders the same intent slightly differently.

Review the snapshot body quickly, accept the intentional change, and continue. Do not treat every snapshot delta as a sign that the replay logic is wrong.

### 10. Preserve the new base architecture

When replaying onto a newer base, the fastest path is often:

- keep the newer constructor or orchestration layout
- identify the specific behavior the source commit was adding
- thread that behavior into the newer structure with the smallest possible change

Trying to force the older file shape back into the newer base usually creates extra churn and more conflicts in later commits.

### 11. Let upstream subsume local duplicates when it can

If the new base already implements the feature you were about to replay, do not preserve an older local alias, flag, or codepath by default just because it existed on the source branch.

Prefer this order:

- keep the upstream spelling and structure
- port only the branch-specific behavior that upstream still lacks
- keep both only when the branch-only behavior does not fit upstream cleanly

This keeps the replay converging toward upstream instead of accumulating parallel ways to do the same thing.

### 12. The fast path is "apply, record, checkpoint"

Do not turn every replay into a manual redesign exercise.

For a normal commit:

1. inspect it just enough to know what kind of replay it is
2. try the cherry-pick
3. if it applies cleanly, commit it and record deferred validation
4. validate the combined behavior at the next checkpoint

After the checkpoint passes, assume its commits are still needed and adequately
coded unless the replay gives you evidence to the contrary.

### 13. Skip a commit only when its intent is truly obsolete

The correct question is not "can I make the patch disappear?" It is "has upstream already made this commit's behavior unnecessary?"

Do not skip a commit merely because:

- the old patch conflicts badly
- the file moved
- the deciding validation currently fails earlier for some unrelated reason

Do skip a commit when you can show that upstream already covers the behavior or makes it irrelevant, and no branch-only behavior remains to port forward.

### 14. Reuse conflict knowledge across later commits

One upstream refactor often produces a whole family of similar replay issues. When you notice one, write it down and expect it again.

Common examples:

- a test file was split into helper modules, so later commits touching the same behavior need the same test-location adjustment
- an older constructor/call sequence was replaced by a newer builder or orchestration layer, so later commits need the same newer flow preserved
- files, metadata, or generated assets moved to a different module, crate, or directory, so later commits must follow the new location rather than restoring the old layout

That short note in the ledger is cheaper than solving the same structural mismatch three times.

### 15. Record environment-only failures once

Some failures are about the replayed code. Others are just properties of the current machine or sandbox.

When you confirm an environment-only failure using the
[validation evidence rules](#6-validate-the-replayed-commit), record it once and
stop re-learning it every few commits. Recheck when the relevant environment
changes or a new failure has a different signature.

### 16. Anticipate hook and worktree constraints

If the repo uses commit hooks that run heavy lint or Bazel steps, or if the worktree stores Git metadata outside your writable sandbox, plan for that before the final commit.

The replay itself may validate cleanly while the default `git commit` path still fails for reasons that are unrelated to the replayed patch. Knowing that early helps you choose the right commit path without losing momentum.

## Suggested Command Sequence

Apply the logging and ledger rules from Setup to formatter and validation
commands below; redirection is omitted here for readability.

For a normal commit eligible for the current checkpoint:

```bash
git show --stat --summary --format=medium <sha>
git cherry-pick --no-commit <sha>
git status --short
git diff --cached --stat
git diff --cached -- <interesting paths>
git commit -m "<intent subject>" -m "Validation: deferred to checkpoint <name>"
```

At the checkpoint, run the formatter and combined targeted tests through the
logging helper, inspect results, and record which entries they cover. Stop early
for the immediate-validation boundaries; eight commits is a ceiling, not a quota.

For a `!exec ` commit:

```bash
git show --stat --summary --format=medium <sha>
git status --short
<exact command after !exec >
git status --short
git add -A
git commit -m '!exec <exact command>'
```

Repeat until every entry in the captured queue is accounted for and every
checkpoint has recorded results.

## Finish Criteria

The replay is complete when:

- every commit in the fixed source range has been replayed or explicitly skipped with evidence
- the ledger records replay decisions and validation evidence, including log paths
- each replayed commit has the correct message shape for its type
- replay-specific compatibility fixes belong to the appropriate replayed commits or unsquashed owning fixups
- no checkpoint or packaging validation obligation remains deferred or unaccounted for
- every kept `[bug test]` commit either passes on the new base by itself or is immediately followed by the `[bug fix]` commit whose validation makes it pass
- the branch is clean
- the final targeted validation passes
- the complete Rust workspace `just test` suite passes after the full replay;
  this final run is authorized by the update workflow without separate approval
- a final Rust workspace `cargo build` passes after the full replay, even if all
  focused tests passed earlier
- repo-root `nix build` passes after the final Cargo workspace build

Report replay completion separately from validation success. A known upstream
failure still leaves the passing-suite criterion unmet. Include final SHAs,
queue/checkpoint audit, focused and full-suite results, lint/format, Cargo/Nix
builds, packaged version smoke check, and measured timing. Do not rerun the full
suite solely for final lint/format; inspect those diffs as required by `AGENTS.md`.

Include concrete recommendations for making subsequent weekly replays faster.
Use the recorded costs to prioritize them, distinguish measured savings from
estimates, and include any prerequisite ordering changes established by deferred
checks. Recommend retaining useful updates to these instructions alongside the
replayed history. Recommendations do not retroactively waive this run's checks
or authorize history rewriting.

Record reliability improvements that require changes to the tests as separate
maintenance. In v0.172.0, the live marketplace import took 57.4 seconds against
a 60-second limit. A deterministic transport fixture could cover its functional
assertions while a separate live check verifies the external integration. Two
shell proxy cases timed out in the full suite and passed on focused reruns.
Their two-second event deadline and five-second command timeout merit
investigation. Preserve the original result and leave the cause open until
there is evidence for it.

Confirm at the end:

```bash
git status --short
git log --oneline --decorate -n 10
```

### Report upstream features adjacent to our fork features

Review upstream changes between the old and new bases for features that overlap
with our fork features or serve closely related user workflows. Use `wf_features/`
as the checklist. Include relevant upstream features even when their changes
produce no merge conflicts or our feature remains unchanged.

Record findings in the replay ledger as the update proceeds. Present the upstream
feature overlap report only after the update is complete, as part of the final
completion report. Do not deliver it during replay or at intermediate checkpoints.

For each item, explain:

- What the upstream feature does, with a link to its upstream PR or commit.
- Which fork feature is related, and how their behavior overlaps or differs.
- Whether we retained our feature unchanged, adapted it, partially removed it,
  or removed it entirely, and why.
- For adaptations, what specifically changed in our feature, its resulting
  user-visible behavior, and which fork-specific capabilities remain.
- For removals, which behavior upstream now supplies and whether any previous
  fork behavior was lost.

Describe observable behavior clearly; listing conflicted files or saying
“adapted to upstream” is insufficient. Identify unresolved overlaps or uncertain
behavior explicitly.

## Optional post-update autosquash

After completing the update, check for `fixup!` commits above the new upstream
base. If any remain, offer to run an interactive rebase with autosquash to fold
them into their owning commits. Wait for the user's agreement before rewriting
history. If there are no fixups, no offer is needed.

Before rebasing, require a clean working tree and preserve the current tip on a
backup branch with an unused name. For example, replacing the version below with
the actual new base:

```bash
git branch backup/pre-autosquash-v0.116.0 HEAD
git rebase -i --autosquash rust-v0.116.0
```

Resolve conflicts by intent using the rebase guidance in `AGENTS.md`. Preserve
the retained commit messages, including `!exec` and `!instruct` text, and keep
intentional bug-test/fix pairs adjacent. The rebase applies the committed changes;
do not rerun their recorded generation commands as part of this history cleanup.

Afterward, compare the final tracked tree against the saved pre-rebase tip and
confirm that the working tree is clean:

```bash
git diff --exit-code backup/pre-autosquash-v0.116.0 HEAD --
git rev-parse backup/pre-autosquash-v0.116.0^{tree} HEAD^{tree}
git status --short
```

If the diff is empty, the tree hashes match, and the working tree is clean, the
final file contents and modes are unchanged, even if conflicts required manual
resolution. Reuse the completed update's validation evidence. Do not repeat the
full test suite, Cargo/Nix builds, lint, or formatting solely because history was
rewritten. This exception takes precedence over the generic post-rebase build
requirements in `AGENTS.md`; it does not waive outstanding validation from the
update itself or turn a known test failure into a pass.

If the trees differ, inspect and explain every difference. Restore unintended
changes; validate intentional changes with the affected checks, including any
full-suite or build requirements that apply under `AGENTS.md`.

Record the backup ref, pre/post commit IDs, folded fixups, conflict resolutions,
tree comparison and validation decision in the replay ledger. Preserve the
backup and original validation records so their old commit IDs remain traceable.
Existing packaged binaries retain their pre-rebase embedded source revision.

## After finishing

Once final validation and any upstream failure comparisons are complete, recorded
in the ledger, and no build or test is using the directories, remove temporary
build artifacts created for this replay. Inspect the paths and resolve symlinks
first: remove the replay's separate upstream comparison Cargo target (for example,
`personal/replay-v0.160.0/baseline-target/`) and any accidental Cargo `target/`
inside its replay worktree. Remove other replay-specific temporary build caches
that are no longer needed. These are rebuildable artifacts, not replay history.

After every update, also remove the original checkout's entire
`codex-rs/target/debug` directory, including compiled dependencies, test binaries,
build-script output, and incremental files. When using a separate replay worktree,
this means the original checkout's debug cache, not just an accidental target
inside the replay worktree. Resolve the path and check that no process is using
it before deletion; record the cleanup and reclaimed space in the ledger.

This final debug-cache cleanup applies even when `codex-rs/target` is the selected
persistent Cargo target. Retain its artifacts between attempts while the update
is in progress, then remove the debug directory after all validation, comparisons,
and follow-up tests finish. Later debug builds will recreate it.

Keep the target directory itself and its other profiles, any native/V8 inputs
still needed by it, and the replay worktrees, ledger, queue, and logs. Preserve
other targets still selected by the launcher or `CARGO_TARGET_DIR`. If a build or
test still needs a directory scheduled for cleanup, wait until it finishes and
record any cleanup that must be deferred.
