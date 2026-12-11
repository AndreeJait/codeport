# Changelog

All notable changes to Codeport are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/). Before 1.0, minor versions may contain breaking changes.

## [Unreleased]

### Added
- Push notifications (Web Push with VAPID, RFC 8291 encryption) when a task ends, Claude waits for a permission answer, or a long reply finishes. Per-device opt-in and per-user event choices in Account → Notifications; payloads carry no prompts or output.
- Installable app (web app manifest, icons, service worker); iPhone and iPad get push from the home-screen app.
- Scheduled tasks: run a prompt on a cron schedule in any IANA timezone, with a preview of the next runs, overlap protection and *Run now*.
- Webhooks: start a task from n8n, CI or a script with a per-webhook token (stored hashed), a prompt template with `{{input}}`, a status URL and an optional callback when the task ends.
- Schedules and webhooks run as their creator, whose access is checked again on every run.
- Web terminal: a shell or an interactive Claude in a project's folder, in the browser (xterm.js). It keeps running when you leave, replays its output when you come back on any device, and can continue a stopped session (`claude --resume`). Owner-only, audited, admins only by default (`CODEPORT_TERMINAL`), with a key bar on phones.

## [0.1.0] - 2026-12-11

First release.

### Accounts and security
- Admin-created accounts only, with no self-signup. Passwords are hashed with argon2id.
- TOTP two-factor authentication with recovery codes. It is required for everyone in `public` mode.
- Server-side sign-in sessions, with an idle timeout, a maximum lifetime and a list of signed-in devices you can revoke.
- Rate limiting and account lockout after repeated failed sign-ins.
- Origin-based CSRF checks, which are strict in `public` mode, plus security headers (CSP, HSTS, frame denial).
- Optional Cloudflare Access token check on every API request.
- Audit log of sign-ins, admin actions, session control and permission answers.
- `codeport admin` commands on the server for account recovery.

### Workspaces and folders
- Workspaces with owner, editor and viewer roles.
- Admins allowlist folders and assign them to workspaces. Every path from a request is resolved and checked against the user's projects.
- Per-workspace defaults: permission mode, model and budget cap.

### Claude sessions
- Lists every Claude Code session on the server, including ones started in the terminal or Claude Desktop, indexed from `~/.claude`.
- Live chat in the browser:
  - streamed replies and tool calls;
  - approve or deny permission prompts;
  - interrupt and stop;
  - resume any past session.
- Sessions keep running when the browser closes. Idle processes are stopped and resumed on the next message.

### Files, changes, tasks and usage
- Read-only file browser per project. Viewers cannot open files that usually hold secrets.
- Git status and unified or split diffs, for the project or a task's worktree.
- Background tasks: queue a prompt, optionally in its own git worktree and branch, and get a browser notification when it finishes.
- Token and cost usage per user, project, workspace and day.

### Deployment
- Docker images for the daemon (Ubuntu, the Claude Code CLI, mise) and the web app, with `compose.yml`.
- Komodo Stack template, Cloudflare Tunnel profile and an option to join an existing proxy network (`compose.shared-network.yml`).
- Claude's environment in the container:
  - git identity and GitHub token from environment variables, with `gh` included;
  - `host.docker.internal`;
  - toolchains installed with mise;
  - optional memory and CPU limits;
  - optional Docker access (`compose.docker.yml`).
- Daily SQLite backups with retention, a `codeport backup` command and a restore guide.
- CI runs formatting, lint, tests, image builds and dependency audits.

[Unreleased]: https://github.com/AndreeJait/codeport/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/AndreeJait/codeport/releases/tag/v0.1.0
