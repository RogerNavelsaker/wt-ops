# wt-ops

Parallel worktree hygiene and cleanup companion for `/workspace/<owner>/<repo>/<branch>`.

## Commands

- `wt-ops status [--owner <OWNER>] [--jobs <N>]` — Inspect all discovered worktrees in parallel, reporting branch, dirty state, `merged_into_main`, and any per-worktree git errors.
- `wt-ops prune [--owner <OWNER>] [--jobs <N>] [--apply --yes]` — Dry-run by default; with `--apply --yes`, removes clean worktrees whose branch is merged into `origin/main` and exits non-zero if any removal fails.
- `wt-ops doctor` — Check environment prerequisites (`git` availability and `/workspace` readability).
- `wt-ops completions <SHELL>` — Generate shell completions.
- `wt-ops capabilities` — Report machine-readable CLI capabilities.

## Output Formats

Global flags:

- `--format table|json|toon` — Select output format. When stdout is piped (non-TTY), output defaults to `json`.
- `--robot` — Shorthand for machine-readable JSON output.
- `--quiet` — Suppress non-essential human output.
