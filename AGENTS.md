## graphify

This project has a knowledge graph at graphify-out/ with god nodes, community structure, and cross-file relationships.

When the user types `/graphify`, use the installed graphify skill or instructions before doing anything else.

Rules:
- For codebase questions, first run `graphify query "<question>"` when graphify-out/graph.json exists. Use `graphify path "<A>" "<B>"` for relationships and `graphify explain "<concept>"` for focused concepts. These return a scoped subgraph, usually much smaller than GRAPH_REPORT.md or raw grep output.
- Dirty graphify-out/ files are expected after hooks or incremental updates; dirty graph files are not a reason to skip graphify. Only skip graphify if the task is about stale or incorrect graph output, or the user explicitly says not to use it.
- If graphify-out/wiki/index.md exists, use it for broad navigation instead of raw source browsing.
- Read graphify-out/GRAPH_REPORT.md only for broad architecture review or when query/path/explain do not surface enough context.
- After modifying code, run `graphify update .` to keep the graph current (AST-only, no API cost).

## Issue automation

- Work on one GitHub issue at a time, from a branch named `fix/issue-NUMBER-short-description`.
- Keep orchestration changes separate from issue fixes; use a worktree when the main worktree is dirty.
- The reusable workflow lives in `scripts/issue-orchestrator.py` and defaults to read-only dry-run mode.
- Durable state is written below `.issue-orchestrator/`, which is ignored and must never contain tokens.
- Do not run the GUI or daemon as root, perform physical hardware writes, change host configuration, or bypass branch protection.
- Required validation for Rust changes is `cargo fmt --all -- --check`, locked workspace build/test, and locked Clippy with warnings denied. Missing local tooling is a blocker, not a passing result.
- Open a PR only after the relevant local checks and independent review pass. Use `Fixes #NUMBER` only for a complete fix; otherwise use `Refs #NUMBER` and leave the issue open.
- Resume with `python3 scripts/issue-orchestrator.py --resume --list`; use `--apply` only after reviewing the dry-run plan.

## Mandatory Git, GitHub, and development checkpoints

Apply this policy to repository development tasks. The stable branch is `main`; `Dev` is the
development integration branch.

### Before development

- Inspect the current branch, worktree status, worktrees, remotes, and recent commits.
- Fetch the relevant remote branches before selecting a base. Confirm that `Dev` is the intended
  base; do not infer it from a terminal label or stale tracking refs.
- Identify and preserve existing user changes. Never discard, overwrite, or stage unrelated work.
- Create an appropriately named feature, fix, security, or documentation branch when the task
  should not be developed directly on its authorized integration branch. Issue work must follow the
  issue-specific branch rule above.

### During development

- Commit completed logical milestones using descriptive Conventional Commit messages. Mark
  incomplete safety-critical work clearly as work in progress.
- Stage only files related to the current task; review the staged diff before committing. Do not
  use `git add .` when unrelated or user-owned changes may be present.
- Run the relevant validation checks before creating a commit described as validated. Do not bypass
  failed checks or weaken tests to obtain a pass.
- Never include credentials, private diagnostic information, temporary build files, or unnecessary
  binary packages in commits.

### GitHub backup and review

The repository owner authorizes automatic commits and pushes to appropriate development and feature
branches. After each meaningful checkpoint:

1. Review the diff and run the appropriate validation checks.
2. Create a descriptive commit containing only task-related files.
3. Push the current authorized development branch, or the dedicated feature branch when one is in
   use. Configure upstream tracking when needed.
4. Verify that the pushed commit exists on GitHub and record its SHA and remote branch.
5. Create or update a pull request targeting `Dev` when appropriate. Use a draft pull request for
   incomplete or physically unverified safety-critical work.

Respect branch protection and required reviews. Do not automatically merge safety-critical
hardware changes.

### Prohibited Git operations

- Never push development changes directly to `main`.
- Never force-push, perform destructive resets, destructively rebase shared branches, delete remote
  branches without approval, or overwrite another contributor's work.
- Never bypass branch protection or failed CI checks, or publish a release without approval.
- Never expose credentials or private hardware identifiers.
- If authentication, sandbox permissions, or network restrictions prevent a push, use the normal
  approval process or report the exact blocker. Never bypass security restrictions.

### Final development report

Report the current branch and base, commit messages and SHAs, remote branch and push status, CI
status when available, pull request URL when applicable, remaining uncommitted changes, and known
blockers.
