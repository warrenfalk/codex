# Worktree workers

A coordinator in a local TUI can ask Codex to provision a project worktree and
start a regular Codex thread in it. The worker has its own workspace and remains
openable in the TUI and resumable by thread ID.

## Configuration

Opt in through `$CODEX_HOME/worktree-workers.toml` (normally
`~/.codex/worktree-workers.toml`). Key each project by the canonical absolute
path to the coordinator's Git checkout root.

```toml
[projects."/home/warren/source/asteroid-vulkan"]
provisioner = "/home/warren/source/asteroid-vulkan-tools/mk-fork"
worktree_root = "/home/warren/source/asteroid-vulkan-worktrees"
worker_permissions = "trusted-workspace-conservative"

[projects."/home/warren/redbook/redbook"]
provisioner = "/home/warren/redbook/local-tools/bin/mk-worktree"
worktree_root = "/home/warren/redbook/thread"
accepts_branch = true
worker_permissions = "trusted-workspace-conservative"
```

Use the actual absolute helper path on the machine. The provisioner runs on the
TUI host from the source checkout, with the host environment. Codex does not
search the model shell's PATH or evaluate a shell function or project environment
to choose an executable. The executable must live outside the coordinator
checkout and worker directory. Keep the file and any code it runs under user
control because the provisioner runs with the TUI host's filesystem access.
Codex invokes it with the worktree name, and a second branch argument only when
the caller supplies one and `accepts_branch` is enabled. The provisioner decides
whether to create or reuse the checkout and which branch to select. On success
it prints one absolute checkout path to stdout. Use stderr for other output.

The returned checkout must resolve to a registered linked worktree of the
coordinator's repository, have a branch checked out, and sit under
`worktree_root`. The root is a containment boundary and must be separate from
the coordinator checkout. It does not supply a naming or branch convention.

## Launch and reuse

- `start_worktree_worker` takes a `name`, an optional `branch`, and a `prompt`.
  It uses the ordinary TUI tool approval path. The coordinator remains in its
  current checkout.
- The worker starts with its checkout as its runtime workspace root and uses
  the configured named permission profile. The default is `:workspace`.
  Use a checkout-scoped profile with `":git_metadata" = "write"` if the worker
  needs sandboxed commits or merges. Git refs and objects are shared by linked
  worktrees. A worker's profile may also allow reads and explicitly configured
  cache writes.
- The result includes the worker thread ID, checkout path, actual branch, and
  launch state. Use the normal thread read, wait, and messaging tools with that
  ID. Open the worker directly to interact with it or answer its approvals.
- Repeating a launch for the same checkout returns its existing, unarchived
  worker without sending the prompt again. Launching after a provisioning error
  can reuse the checkout through the project script. If an initial assignment
  fails after thread creation, inspect the returned thread before sending more
  input. The provisioner owns checkout cleanup.

## Validation

Use a real Git repository and a fixture provisioner to exercise branch argument
forwarding, absolute output validation, worker thread startup, checkout-scoped
workspace roots, and reuse without starting a second worker turn. Confirm that
a returned unrelated repository or a path outside the configured root cannot
start a worker.
