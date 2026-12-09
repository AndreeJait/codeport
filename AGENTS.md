# AGENTS.md

Rules for any AI agent (Claude Code etc.) working in this repository.
Full design: [docs/DESIGN.md](docs/DESIGN.md).

## Start and end every session with the tracker
- The tracker `docs/TRACKER.md` is **local only** (excluded via `.git/info/exclude`, never committed). If it exists:
- **Start:** read `docs/TRACKER.md` ("How to resume"), then `git status` and `git log`. Continue the `[~]` task, or the first `[ ]` in the current phase.
- **While working:** mark the task `[~]` as soon as you start it.
- **Before stopping** (task done, blocked, or the session is ending): tick or mark tasks, update "Current phase / Next action", record new decisions in the Decisions table, and add a Log line. Never leave the tracker out of date.

## Project
Codeport: a self-hosted, multi-user web app to run and manage Claude Code on a server.
- `web/`: Next.js (App Router, TypeScript, Tailwind + shadcn/ui). UI plus a proxy only; no business logic, no secrets. Next.js 16+ differs from older versions: follow `web/AGENTS.md` and read `web/node_modules/next/dist/docs/` before writing web code.
- `daemon/`: Rust (axum, tokio, sqlx/SQLite). Owns all logic: auth, RBAC, sessions, the `claude` CLI process, files, git, tasks.
- `~/.claude` is the source of truth for transcripts. SQLite stores only app data.

## Git & commits
- **Never add a `Co-Authored-By` line or any other AI attribution** (no "Generated with Claude Code") to commits or PR descriptions.
- Commit or push only when asked. Default branch is `master`. Work on a feature branch and open a PR; never push directly to `master` (except the initial setup).
- Never commit secrets (`.env`, tokens, `~/.claude` contents).

## Runtime & tooling
- **Docker only.** Do not install Rust, Node, pnpm or other toolchains on the host. Build, run, test and lint inside containers: `scripts/cargo.sh`, `scripts/node.sh`, `compose.dev.yml`.
- Deployment: **Komodo** builds images on the server (registry `local`, or `ghcr` when configured) and deploys this repo's `compose.yml` as a Stack. Do not add systemd units or host-level installs.
- The daemon image is Ubuntu 24.04 + the `claude` CLI + mise. It runs as `PUID`/`PGID` (default 1000) with `HOME=$HOST_HOME` (the host user's home). The host `~/.claude` **directory** (with `CLAUDE_CONFIG_DIR=$HOST_HOME/.claude`) and project roots are mounted at the **same absolute paths** as on the host, so transcripts and `--resume` work across the host and the container. Never bind-mount `~/.claude.json` as a single file (see docs/SPIKE.md §5).
- No root/sudo and no Docker socket in containers by default.

## Claude CLI integration (verified in docs/SPIKE.md)
- Always spawn with `--permission-prompt-tool stdio`; without it, permission prompts are silently auto-denied.
- `acceptEdits` auto-approves simple file commands (`rm`, `mv`) in cwd. Always pass generated `--settings` with the workspace's `permissions.ask` rules.
- Don't use `claude --bg` for tasks; run headless `claude -p` stream-json processes.
- Test fixtures must be sanitized (`spike/sanitize.py`): no usernames, home paths, account/org IDs, emails or personal skills/plugins.
- Public access goes through **Cloudflare Tunnel** (`cloudflared` service). The daemon is never published on a host port.

## Open source
- This is a public open-source project. Code, docs and examples must work for **any** user and host.
- Never hardcode personal values (usernames, `/home/<user>`, IPs, domains, emails). Use config/env (`HOST_HOME`, `PUID`/`PGID`, `PUBLIC_URL`, …) with documented defaults in `.env.example`.
- Write code, comments, docs and commit messages in English.
- Don't use Anthropic or Claude logos or branding. "for Claude Code" is fine as a description; the project is not affiliated with Anthropic.

## Product rules
- Access mode is configurable (`ACCESS_MODE=local|private|public`). Treat `public` as the default threat model: argon2id passwords, TOTP 2FA, server-side sessions, rate limiting, CSRF/Origin checks, security headers, audit log.
- Users are organized in **workspaces (teams)**. Global roles: `admin`, `user`. Workspace roles: `owner`, `editor`, `viewer`.
- **Only admins can create users.** No self-signup.
- The default permission mode for Claude sessions is **`acceptEdits`**.
- Folder access is **configurable**: an admin allowlist of roots, then folders assigned per workspace. Every file path must be canonicalized and checked against the user's allowed projects.
- Parse Claude transcript JSONL tolerantly: unknown record types are ignored, never fatal.
