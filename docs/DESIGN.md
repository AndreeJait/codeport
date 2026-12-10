# Codeport — Assessment & Design (draft v0.2, 2026-12-09)

A self-hosted, multi-user admin panel to run and manage Claude Code on this server from a browser.
Stack: **Next.js (UI) + Rust (daemon)**, everything in **Docker**, deployed with **Komodo**, published via **Cloudflare Tunnel**.

### Decisions so far
| Topic | Decision |
|---|---|
| Access | Configurable (LAN / private network / public). Primary target: **public via Cloudflare Tunnel**, so login must be production-grade |
| Users | **Multi-user, organized in workspaces (teams).** Only admins create users (no self-signup) |
| Default permission mode | **`acceptEdits`**: file edits are auto-accepted; shell commands still need approval in the UI |
| Folders | **Configurable allowlist** of folders, managed by an admin and assigned per workspace |
| Runtime | **Docker only.** Nothing (Rust, Node) is installed on the host, dev included |
| Deploy | **Komodo** stack from the GitHub repo |
| Repo | User initializes the GitHub repository |

---

## 1. Assessment

### 1.1 Reference environment
The first deployment target (any similar Linux host works):
| Item | State |
|---|---|
| Host | Ubuntu 24.04, x86_64, 4 vCPU, ~12 GiB RAM, Docker |
| Claude Code | `2.1.x` on the host, logged in with a claude.ai account (OAuth) |
| Session data | `~/.claude/projects/<encoded-cwd>/<session-id>.jsonl`, `~/.claude/file-history/`, `~/.claude/history.jsonl` |
| Projects | several repos under `~/workspace/` |
| Host tooling | git, tmux, docker, sqlite3. Node.js and Rust are **not** installed on the host; they live in containers |

### 1.2 Claude Code features we wrap
| Need | Built-in feature |
|---|---|
| Chat from code | `claude -p --input-format stream-json --output-format stream-json --include-partial-messages` (same protocol as the Agent SDKs) |
| Approvals in the UI | `--permission-prompts host` / `--permission-prompt-tool` |
| Resume / fork / name | `--resume <id>`, `--session-id`, `--fork-session`, `-n` |
| Background tasks | ~~`claude --bg`~~ (rejected after P0: TUI-only). Use headless `claude -p` stream-json processes run by our TaskRunner |
| Isolation | `-w/--worktree` (each task gets its own git worktree) |
| Limits | `--max-budget-usd`, `--model`, `--effort`, `--permission-mode`, `--allowedTools/--disallowedTools` |
| Container auth | `claude setup-token` creates a long-lived token, passed as `CLAUDE_CODE_OAUTH_TOKEN` |

### 1.3 Existing products
| Product | Relationship |
|---|---|
| Claude Desktop → SSH remote sessions (official) | Keep using it alongside our app. Sessions are interoperable if we share `~/.claude` (see §5.2) |
| Remote Control (official) | Optional per-session toggle later |
| claudecodeui / CloudCLI UI (AGPL-3.0) | UX reference only, no code copied (clean-room) |

### 1.4 Risks
1. **The transcript JSONL format is internal** and changes between versions. → Tolerant parser in one module, with fixture tests and a pinned CLI version in the image.
2. **The permission-prompt message shapes need confirming.** → Spike #1.
3. **One Claude subscription is shared by all users**, so team usage hits the same rate limits. → Global and per-workspace concurrency caps, budgets, and usage reporting per user.
4. **Public exposure:** the app runs shell commands. → §3 security model, plus Cloudflare Access as an optional extra layer.
5. **Folder permissions are not a sandbox.** Claude's Bash tool can reach anything the container can see. → Only allowlisted folders are mounted into the container. Bash still needs approval under `acceptEdits`. Workspaces can also disable Bash.
6. **Claude runs inside a container**, so it only has the toolchains in the image, not the host's. → Ubuntu base + user-space toolchains on a persistent volume (§5.1). No Docker access by default.

---

## 2. Scope

### Phase 1 — foundation + chat
- Auth: login, 2FA (TOTP), sessions, admin-managed users
- Workspaces: create, add/remove members, assign roles, assign folders
- Admin settings: folder allowlist, access mode, defaults, concurrency caps
- Projects (allowed folders) per workspace; sessions list + history viewer
- New session + live chat (streaming, tool cards, approve/deny, interrupt, resume)
- Audit log

### Phase 2 — work visibility
- File explorer + viewer (read-only, path-jailed)
- Git status/diff, side-by-side Monaco diff, per session/worktree
- Background tasks: queue, run, logs, cancel, result, notify
- Usage & cost by user / workspace / project

### Phase 3
- Web terminal (xterm.js) to `claude attach`
- Scheduled tasks (cron), webhooks (e.g. for n8n)
- PWA + push notifications, Remote Control toggle

### Out of scope (v1)
Self-signup, email-based password reset, SSO (possible later via Cloudflare Access), editing files in the UI, multiple Claude accounts

---

## 3. Users, workspaces & security

### 3.1 Roles
**Global role** (on the user):
- `admin`: creates and disables users, resets passwords and 2FA, manages workspaces, folder allowlist and settings. Sees everything.
- `user`: sees only the workspaces they belong to.

**Workspace role** (per membership):
| Action | owner | editor | viewer |
|---|:-:|:-:|:-:|
| View sessions, history, files, diffs | ✅ | ✅ | ✅ |
| Start / chat / resume sessions, queue tasks | ✅ | ✅ | ❌ |
| Approve/deny permission prompts | ✅ | ✅ | ❌ |
| Stop other members' sessions/tasks | ✅ | ❌ | ❌ |
| Manage members, workspace defaults (model, mode, budget, Bash on/off) | ✅ | ❌ | ❌ |
| Assign folders to the workspace | admin only | | |

### 3.2 Folder permissions
- **Level 1, admin allowlist** (`allowed_roots`): host folders that may be used at all, e.g. `$HOST_HOME/workspace/my-app`. Only these are mounted into the container.
- **Level 2, workspace projects:** an admin assigns allowlisted folders to workspaces. A folder can belong to more than one workspace.
- **Enforcement:** every API path is canonicalized (symlinks resolved) and must sit inside a project the user can access. `claude` is spawned with `cwd` = the project, plus `--add-dir` only for that project.
- Sessions started outside the app (host terminal, Desktop) appear in every workspace whose project folder contains the session's `cwd`.

### 3.3 Authentication (public-internet grade)
- Passwords hashed with **argon2id**, minimum length 12, checked against a small common-password list
- **TOTP 2FA** with one-time recovery codes. Required for everyone in `public` mode, for admins in `private` mode, and otherwise when the global setting or one of the user's workspaces requires it (D17). Secrets are encrypted at rest (XChaCha20-Poly1305); each code works once
- Server-side sessions (random 256-bit token, stored hashed), httpOnly + `Secure` + `SameSite=Lax` cookie, idle timeout and absolute lifetime, revocable ("log out all devices")
- Rate limiting: per IP and per account, with lockout and backoff. The real client IP comes from `CF-Connecting-IP`, trusted only when `TRUST_PROXY=cloudflare`
- CSRF: SameSite cookie + `Origin` check against `PUBLIC_URL` on every mutating request and WS upgrade
- Security headers (CSP, HSTS when public, frame-ancestors none)
- First admin: from `CODEPORT_ADMIN_USERNAME`/`CODEPORT_ADMIN_PASSWORD` on first start, or `admin` with a temporary password printed once in the log. Recovery: `docker compose exec daemon codeport admin create|reset-password|reset-2fa|unlock|enable|list`
- Lockout: 5 failed sign-ins (password or 2FA) lock the account for 1 minute, doubling up to 1 hour. Per-IP limit on `/api/auth/*` (10/min) and on the whole API (600/min)
- Admin-set passwords (new users, resets) must be changed at first sign-in
- **Optional defense in depth:** Cloudflare Access (email OTP / Google) in front of the tunnel. When `CF_ACCESS_AUD` is set, the daemon also verifies the `Cf-Access-Jwt-Assertion` JWT.
- Audit log: logins (success/fail), user/workspace changes, prompts sent, approvals, stops

### 3.4 Access modes (config)
| `ACCESS_MODE` | Effect |
|---|---|
| `local` | Plain HTTP allowed, `Secure` cookies off, 2FA optional. Client IP = web container unless `TRUST_PROXY` is set |
| `private` | For Tailscale/VPN. Same as `local`, but 2FA required for admins |
| `public` | `PUBLIC_URL` required, `Secure` cookies + HSTS, 2FA enforced, proxy headers trusted only from Cloudflare |

---

## 4. Architecture

```
 Browser ──HTTPS──▶ Cloudflare ──tunnel──▶ ┌────────────── docker compose (Komodo stack) ──────────────┐
                                           │ cloudflared ──▶ web (Next.js :3000)                       │
                                           │                   │  /api (incl. SSE) proxied (internal)  │
                                           │                   ▼                                       │
                                           │                daemon (Rust/axum :8787, not published)    │
                                           │                 ├─ Auth/RBAC, Workspaces, Settings        │
                                           │                 ├─ SessionManager → spawns `claude` CLI   │
                                           │                 ├─ TranscriptIndexer (watches ~/.claude)  │
                                           │                 ├─ TaskRunner (queue, caps)               │
                                           │                 ├─ FS + Git services (path-jailed)        │
                                           │                 └─ SQLite (volume)                        │
                                           │   mounts: allowed folders, ~/.claude (see §5.2), data vol │
                                           └───────────────────────────────────────────────────────────┘
```

- **`~/.claude` is the source of truth for transcripts.** SQLite holds our data (users, workspaces, permissions, tasks, index, audit).
- Only `web` sits on the network that cloudflared reaches. `daemon` is on an internal network and has no published port.

### 4.1 Rust daemon
Crates: `axum`, `tokio`, `tower-http`, `sqlx` (SQLite, migrations), `notify`, `git2`, `argon2`, `totp-rs`, `governor` (rate limits), `jsonwebtoken` (CF Access), `serde`, `tracing`.
- **Claude invocation** (verified in P0, see SPIKE.md): `claude -p --input-format stream-json --output-format stream-json --include-partial-messages --verbose --permission-prompt-tool stdio --permission-mode <mode> --settings <generated.json> [--resume <id>]`. Send the `initialize` control request first. **`--permission-prompt-tool stdio` is mandatory**, otherwise prompts are auto-denied.
- **Generated per-session settings:** workspace "always ask" rules (default `Bash(rm *)`, `Bash(mv *)`, `Bash(git push *)`, because `acceptEdits` otherwise auto-approves simple file commands), deny rules, and attribution on/off.
- **SessionManager:** one `LiveSession { child, stdin_tx, broadcast_tx, ring_buffer, owner, workspace }` per running chat. The ring buffer lets a reconnecting browser catch up. Idle processes are reaped (and resumed later with `--resume`).
- **Who started what:** each session records the user who started it. Messages from other editors are allowed and attributed in our DB.

### 4.2 Next.js app
App Router, TypeScript, Tailwind + shadcn/ui, TanStack Query, an EventSource (SSE) hook for live sessions, `@monaco-editor/react` (viewer and diff), `react-markdown` + `shiki`. Built as `output: "standalone"` for a small image. Holds no secrets and no business logic: it is UI plus a proxy to the daemon.

### 4.3 Data model (SQLite)
Migrations live in `daemon/crates/store/migrations/` and are embedded in the binary and applied at startup. The DB is `$CODEPORT_DATA_DIR/codeport.db` (WAL, foreign keys on, STRICT tables, timestamps as unix seconds, files 0600). Tables under `-- later phases --` come with P3/P4.
```
users(id, username UNIQUE NOCASE, display_name, password_hash, is_admin, must_change_password,
      totp_secret_enc, totp_enabled, totp_last_step, failed_logins, locked_until, disabled_at,
      created_at, updated_at)
recovery_codes(id, user_id, code_hash, used_at, created_at)
auth_sessions(id, user_id, token_hash UNIQUE, mfa_pending, ip, user_agent, created_at, last_seen_at,
              expires_at, revoked_at)
workspaces(id, name, slug UNIQUE, default_model, default_permission_mode='acceptEdits',
           allow_bash, ask_rules_json, deny_rules_json, attribution_enabled, budget_usd_per_task, max_concurrent, require_2fa, created_at, updated_at)
workspace_members(workspace_id, user_id, role[owner|editor|viewer], PK(workspace_id,user_id))
allowed_roots(id, path UNIQUE, label, enabled)        -- same path on host and in container (D7)
projects(id, root_id, path UNIQUE, name)              -- an allowlisted folder
workspace_projects(workspace_id, project_id)
settings(key PK, value_json)
audit_log(id, user_id, ip, action, target, payload_json, at)
-- later phases --
sessions_index(session_id PK, project_id, title, first_prompt, last_activity, message_count,
               cost_usd, origin[web|cli|desktop|bg], started_by_user_id NULL, jsonl_path, mtime)
session_messages_meta(session_id, message_uuid, sent_by_user_id)  -- who typed what (web only)
tasks(id, workspace_id, project_id, created_by, prompt, model, permission_mode, worktree,
      budget_usd, status, session_id, bg_id, created_at, started_at, finished_at, result_summary, error)
```

### 4.4 API sketch
```
auth      GET /api/auth/config ; POST /api/auth/login, /auth/2fa, /auth/logout
me        GET/PATCH /api/me ; POST /api/me/password ; POST /api/me/2fa/{setup,enable,disable,recovery-codes}
          GET /api/me/sessions ; DELETE /api/me/sessions/:id ; POST /api/me/sessions/revoke-others
admin     GET/POST /api/admin/users ; GET/PATCH /api/admin/users/:id
          POST /api/admin/users/:id/{reset-password,reset-2fa,unlock,revoke-sessions}
          GET/PUT /api/admin/settings ; GET /api/admin/audit?before&user_id&action&limit
          GET/POST /api/admin/roots ; PATCH/DELETE /api/admin/roots/:id ; GET /api/admin/roots/:id/browse?path=
          GET/POST /api/admin/projects ; DELETE /api/admin/projects/:id
workspace GET/POST /api/workspaces ; GET/PATCH/DELETE /api/workspaces/:slug
          GET/POST /api/workspaces/:slug/members ; PUT/DELETE /api/workspaces/:slug/members/:user_id
          GET /api/workspaces/:slug/projects ; PUT/DELETE /api/workspaces/:slug/projects/:project_id
sessions  GET /api/workspaces/:ws/sessions ; GET /api/sessions/:sid
          POST /api/sessions ; POST /api/sessions/:sid/messages
          POST /api/sessions/:sid/permissions/:req ; POST /api/sessions/:sid/interrupt|stop
          SSE  GET /api/sessions/:sid/events   (Last-Event-ID resume; D24)
files     GET /api/workspaces/:ws/projects/:pid/{tree,file,git/status,git/diff}?path=&task=
tasks     GET/POST /api/workspaces/:ws/tasks ; GET /api/tasks/:id ; POST /api/tasks/:id/cancel
          DELETE /api/tasks/:id/worktree ; GET /api/me/tasks/finished?since=   (logs = the task's session)
usage     GET /api/workspaces/:ws/usage?by=user|project|day&days= ; GET /api/admin/usage?by=…|workspace
```

### 4.5 UI screens
Login (+2FA) · Workspace switcher · Dashboard · Project page (Sessions / Files / Changes / Tasks) · Session chat · Tasks board · Workspace settings (members, projects, defaults) · **Admin**: Users, Workspaces, Folders, Settings, Audit log · Profile (password, 2FA, active devices)

---

## 5. Docker & deployment

### 5.1 Images and compose
```
docker/
  daemon.Dockerfile   multi-stage: rust:1-bookworm build → ubuntu:24.04 runtime
                      + git, curl, ca-certs, build-essential, python3, unzip, jq, ripgrep
                      + claude CLI (native installer, version pinned by build arg)
                      + mise (user-space toolchain manager)
                      + APT_EXTRA build arg: extra apt packages, set in Komodo
  web.Dockerfile      node:22-alpine build → standalone runtime
compose.yml           daemon, web, cloudflared (profile "tunnel")
compose.dev.yml       cargo-watch + next dev, source bind-mounted, cargo/pnpm cache volumes
```
- The daemon runs as **`PUID`/`PGID`** (default 1000, the host user that owns the repos), so files Claude edits in your repos keep the correct owner.

**Toolchains: how Claude gets what a project needs (Ubuntu base)**
| Layer | What | Persists across redeploys? | Who changes it |
|---|---|---|---|
| Base image | Ubuntu 24.04 + common build tools | yes (in the image) | repo |
| `APT_EXTRA` build arg | system packages (e.g. `libpq-dev postgresql-client`) | yes (rebuilt into the image) | admin, in Komodo |
| **mise** on volume `ccm-tools` (`~/.local/share/mise`) | node, python, go, rust, java… per project (reads `.tool-versions` / `mise.toml`) | **yes** (volume) | **Claude itself, no root needed** (`mise use node@22`) |
| `npm -g`, `pip --user`, `cargo install` | CLI tools | yes (same volume via `~/.local`) | Claude |

- **No `sudo` / root by default.** The app is public, and root inside a container that has your home folders bind-mounted can damage files and widens the attack surface. Anything apt installed at runtime would also vanish on the next redeploy, so persistent system packages go through `APT_EXTRA` instead.
- Optional toggle `ALLOW_SUDO=true` (off by default) for trusted setups: passwordless sudo for apt. Installs are lost on redeploy.
- **No Docker socket** by default (it is equivalent to root on the host).
- Secrets via env/Komodo secrets: `SECRET_KEY` (cookie signing, TOTP encryption), `CLAUDE_CODE_OAUTH_TOKEN`, `CLOUDFLARE_TUNNEL_TOKEN`, `BOOTSTRAP_ADMIN_*`.
- Volumes: `ccm-data` (SQLite) plus bind mounts for the allowed roots.
- **Adding a new allowed root means changing compose mounts and redeploying.** Simplest approach: mount one parent (e.g. `$HOST_HOME/workspace`) and let the app's allowlist pick sub-folders from it, so no redeploy is needed.

### 5.2 Claude credentials & history — DECIDED: share the host's `~/.claude` (updated after P0 spike)
- Mount **only the directory** `$HOST_HOME/.claude` and set `CLAUDE_CONFIG_DIR=$HOST_HOME/.claude` in the daemon. One history, file history and login across terminal, Claude Desktop and the web app.
- **Never bind-mount `~/.claude.json` as a single file.** The CLI replaces it atomically, so the container would keep a stale copy (SPIKE §5). With `CLAUDE_CONFIG_DIR` the container's own config lives at `~/.claude/.claude.json`.
- The daemon marks admin-allowlisted folders as trusted in that container config (atomic write).
- Mount a `tmpfs` over `$HOST_HOME/.claude/sessions` so container PIDs never reach the host's session registry.
- **Paths must be identical inside and outside the container.** Transcript folders are named after the absolute `cwd` (e.g. `/home/alice/workspace/my-app` → `-home-alice-workspace-my-app`), and `--resume` looks a session up by its cwd. So the container uses `HOME=$HOST_HOME`, and project roots are mounted at the **same absolute path**. Nothing user-specific is hardcoded; `HOST_HOME`, `PUID` and `PGID` come from `.env`.
- Pin the image's CLI version close to the host's (`CLAUDE_VERSION` build arg); download it from the official release bucket and verify its sha256.
- Optional login fallback: `CLAUDE_CODE_OAUTH_TOKEN` from `claude setup-token`.

### 5.3 Build & deploy — DECIDED: Komodo builds on this server, GHCR supported
- **Komodo Builds** (`ccm-daemon`, `ccm-web`) build from the GitHub repo **on this server**, triggered by a GitHub webhook on push to `main`.
- **Image registry is configurable:**
  - `local` (default): images stay on this server, and the Stack uses them directly.
  - `ghcr`: Komodo pushes to `ghcr.io/<owner>/ccm-daemon|ccm-web` (tags `latest` + git sha). Gives you history, rollback and reuse on other hosts.
- `compose.yml` uses `image: ${CCM_IMAGE_PREFIX:-ccm}/daemon:${CCM_TAG:-latest}`, so the same file works for both modes.
- A **Komodo Stack** deploys `compose.yml`, with env/secrets kept in Komodo. Komodo can redeploy automatically after a successful build.
- Optional `.github/workflows/build.yml` (manual trigger) builds and pushes to GHCR from GitHub when the server shouldn't spend CPU on builds.

### 5.4 Cloudflare
Tunnel `ccm.<domain>` → `http://web:3000`. Recommended: a Cloudflare Access policy in front, plus WAF rate limiting on `/api/auth/*`.

---

## 6. Repo layout
```
.
├─ daemon/          Rust workspace: crates/api, crates/claude (stream-json + jsonl), crates/store, crates/auth
├─ web/             Next.js
├─ docker/          Dockerfiles
├─ compose.yml  compose.dev.yml  .env.example
├─ .github/workflows/build.yml
└─ docs/DESIGN.md
```

## 7. Build plan
1. **Spike** (in a container): drive `claude -p` stream-json, capture all event types including permission requests, and save them as fixtures. Confirm token auth in a container and the shared `~/.claude` mount.
2. Scaffold repo, Dockerfiles, compose.dev, CI.
3. Daemon: DB + migrations, auth (argon2, sessions, TOTP, rate limits), admin users, workspaces, roots/projects, audit.
4. Web: login/2FA, admin screens, workspace screens.
5. Transcript indexer + history viewer.
6. Live chat + approvals + interrupt.
7. Files + git diff → background tasks → usage.
8. Hardening: security headers, CF Access JWT, idle reaping, backups of the SQLite volume; Komodo stack + tunnel go-live.

## 8. Open questions
1. §5.1 toolchains: OK with "Ubuntu + mise, no sudo by default, `ALLOW_SUDO` opt-in"?
2. GitHub repo owner/name (needed for the GHCR image names and the Komodo webhook).
