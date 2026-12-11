# Codeport

**A self-hosted, multi-user web control panel for Claude Code.**
Run Claude Code on your own server and manage it from any browser: start sessions, chat, review history, files and diffs, and run background tasks, as a team.

> Status: **0.1.0**, the first release. Expect rough edges; see [CHANGELOG.md](CHANGELOG.md). Design: [docs/DESIGN.md](docs/DESIGN.md).
> Codeport is an independent community project. It is not affiliated with or endorsed by Anthropic.

---

## The problem

Claude Code works best on a machine that is always on, already has your repositories, and can run long tasks: a home server, a VPS, a dev box. Managing it there is painful:

1. **It's tied to a terminal.** To start or continue a session you SSH in, find the right folder and attach to the right process. From a phone or a borrowed laptop, that is close to impossible.
2. **Sessions are invisible.** Every conversation is saved as a JSONL file under `~/.claude/projects/`. There's no overview of what ran, in which project, what it cost, or what it changed.
3. **Long work blocks you.** Background tasks ("fix these tests", "upgrade this dependency") need a terminal kept open or tmux juggling, and nothing tells you when they finish.
4. **Reviewing changes is awkward.** Seeing which files Claude touched and the diff means jumping between the terminal, git and an editor.
5. **It's single-person.** A team sharing one server has no accounts, no roles, no per-project access control and no audit trail of who asked Claude to do what.
6. **Remote access is risky.** Opening a server that can run shell commands to the internet needs real authentication, and few tools provide it.

Official tools cover parts of this: Claude Desktop can connect to a remote machine over SSH, and Remote Control can drive a running session. Neither gives you a **team-wide, self-hosted dashboard** for one server.

## What Codeport does

- 🔐 **Accounts built for the public internet:** admin-managed users, 2FA (TOTP), rate limiting, audit log. Works on a LAN, over a VPN, or publicly behind Cloudflare Tunnel.
- 👥 **Workspaces for teams:** owner, editor and viewer roles; each workspace gets its own folders and defaults.
- 📁 **Folder permissions:** admins allowlist which folders exist in the app and assign them to workspaces.
- 💬 **Live chat with Claude Code** in the browser: streaming replies, tool calls, approve/deny buttons, interrupt, resume any past session.
- 🗂️ **Full history:** every session on the server, including ones started from the terminal or Claude Desktop.
- 🧾 **Files & diffs:** browse project files and review changes in a side-by-side diff.
- ⏱️ **Background tasks:** queue a prompt, run it in its own git worktree, get notified when it's done.
- 📊 **Usage:** cost and tokens per user, workspace and project.
- ⏰ **Automation:** run tasks on a schedule, or start them from n8n, CI or a script with a webhook.
- 🖥️ **Web terminal:** a shell or Claude's own interface in the browser, that keeps running when you leave.
- 📱 **Phone-ready:** install it as an app and get push notifications when a task ends, Claude needs your answer, or a long reply finishes.

## How it works

Codeport does not reimplement Claude Code; it **drives the official `claude` CLI** (its stream-json mode) and reads the session files the CLI already writes. Your terminal, Claude Desktop and Codeport all share one history.

- `daemon/`: Rust (axum, tokio, SQLite). Auth, permissions, session processes, files, git, task queue.
- `web/`: Next.js UI.
- Ships as Docker images with a `compose.yml`; works with any Docker host (Komodo, Portainer, plain `docker compose`).

## Quick start

On a Linux server with Docker, where Claude Code is already signed in (`~/.claude` exists):

```sh
git clone https://github.com/AndreeJait/codeport.git && cd codeport
cp .env.example .env
# Edit .env: PUID/PGID (`id -u`, `id -g`), HOST_HOME (`echo $HOME`),
# CODEPORT_PROJECTS_ROOT (the folder with your repositories), CLAUDE_VERSION (`claude --version`).
docker compose up -d --build
docker compose logs daemon | grep "first admin"   # temporary admin password, shown once
```

Open `http://127.0.0.1:3000` on the server, or `ssh -L 3000:127.0.0.1:3000 <server>` and open it on your machine. Then:
1. Sign in as `admin` and choose a new password.
2. **Admin → Folders:** allow a folder and add projects from it.
3. **Admin → Workspaces:** create a workspace. In its **Settings**, assign the projects and add people.
4. Open the workspace and start a session.

To use it from anywhere, put it behind Cloudflare Tunnel with `ACCESS_MODE=public`. 2FA then becomes mandatory; see [DEPLOY.md §5](docs/DEPLOY.md#5-cloudflare-tunnel-public-access).

## Documentation

- [docs/DEPLOY.md](docs/DEPLOY.md): plain `docker compose`, Komodo, Cloudflare Tunnel and Access, security checklist, backups, Claude's environment in the container, push notifications.
- [docs/CONFIGURATION.md](docs/CONFIGURATION.md): every setting.
- [SECURITY.md](SECURITY.md): trust model and how to report a vulnerability.
- [docs/DESIGN.md](docs/DESIGN.md): architecture and decisions.

**Before you invite people:** workspace editors can have Claude run any command on the server, so give that role only to people you'd give a shell.

## Requirements

- A Linux server with Docker
- A Claude subscription or API key usable by Claude Code

## Contributing

Contributions are welcome! See [CONTRIBUTING.md](CONTRIBUTING.md). Security issues: [SECURITY.md](SECURITY.md). AI agents working in this repo must follow [AGENTS.md](AGENTS.md).

## License

[Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
