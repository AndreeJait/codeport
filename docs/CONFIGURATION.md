# Configuration reference

Codeport is configured with environment variables: a `.env` file next to `compose.yml`, or a Komodo Stack's *Environment*. [`.env.example`](../.env.example) has the same settings with comments. Only `HOST_HOME` is required; everything else has a default.

Changing a variable needs a redeploy (`docker compose up -d`). Variables marked **build** are image build arguments, so they also need a rebuild (`docker compose up -d --build`, or *Deploy* in Komodo).

## Host and folders

| Variable | Default | Meaning |
|---|---|---|
| `HOST_HOME` | (required) | Home folder of the host user, e.g. `/home/alice`. Claude runs with this `HOME`, and `~/.claude` is mounted from it at the same path. |
| `PUID` / `PGID` | `1000` | User and group IDs Claude and the daemon run as (`id -u`, `id -g`). Files Claude writes belong to them. |
| `CODEPORT_HOME` | `$HOST_HOME/.codeport` | Codeport's own files: `data/` (database, `secret.key`, `backups/`) and `tools/` (toolchains). |
| `CODEPORT_PROJECTS_ROOT` | `$HOST_HOME/workspace` | Folder mounted for Claude to work in, at the same path. Admins then allow folders inside it in the app. |

## Access

| Variable | Default | Meaning |
|---|---|---|
| `ACCESS_MODE` | `local` | `local` (this machine or a trusted LAN), `private` (VPN), or `public` (internet). `public` enforces secure cookies, 2FA for everyone, HSTS and a strict Origin check. |
| `PUBLIC_URL` | (empty) | The address people open, e.g. `https://codeport.example.com`. Required in `public` mode. |
| `CODEPORT_WEB_BIND` / `CODEPORT_WEB_PORT` | `127.0.0.1` / `3000` | Host address and port of the web UI. Not used with `compose.shared-network.yml`. |
| `TRUST_PROXY` | `none`, or `cloudflare` in public mode | Which header has the real client IP for rate limits and the audit log: `none`, `cloudflare` (`CF-Connecting-IP`) or `xff` (`X-Forwarded-For`). |
| `CODEPORT_SHARED_NETWORK` | (empty) | With `compose.shared-network.yml`: an existing Docker network (e.g. your `cloudflared`'s) that the web container joins. |
| `CODEPORT_WEB_CONTAINER_NAME` | `codeport-web` | Web container name on the shared network. |
| `CF_ACCESS_TEAM_DOMAIN` / `CF_ACCESS_AUD` | (empty) | Cloudflare Access team domain and application AUD tag. When set, every API request needs a valid Access token. |
| `COMPOSE_PROFILES` | (empty) | `tunnel` starts the bundled `cloudflared`. |
| `CLOUDFLARE_TUNNEL_TOKEN` | (empty) | Token for the bundled `cloudflared`. |

## Accounts and sign-in

| Variable | Default | Meaning |
|---|---|---|
| `CODEPORT_ADMIN_USERNAME` / `CODEPORT_ADMIN_PASSWORD` | `admin` / generated | First admin, created only when there are no users. A generated password is printed once in the daemon log. Remove the password after the first start. |
| `CODEPORT_SESSION_IDLE_MINUTES` | `720` | Sign-out after this much inactivity. |
| `CODEPORT_SESSION_MAX_DAYS` | `14` | Sign-out after this long, active or not. |
| `CODEPORT_SECRET_KEY` | file `data/secret.key` | Key that encrypts 2FA secrets (base64 of 32 bytes). Losing it means every user sets up 2FA again. |

## Claude

| Variable | Default | Meaning |
|---|---|---|
| `CLAUDE_VERSION` | (see `.env.example`) | **build** Claude Code version in the image. Keep it at the host's `claude --version`. `latest` and `stable` also work. |
| `CLAUDE_CODE_OAUTH_TOKEN` | (empty) | Sign-in fallback from `claude setup-token`, if the shared `~/.claude` login doesn't work in the container. |
| `CODEPORT_MAX_LIVE_SESSIONS` | `8` | Most `claude` processes running at once. |
| `CODEPORT_CLAUDE_IDLE_MINUTES` | `15` | Stop a `claude` process this long after its last turn. It resumes on the next message. |
| `CODEPORT_INDEX_INTERVAL_SECS` | `3` | How often `~/.claude/projects` is rescanned for session changes. |

## Claude's environment

See [DEPLOY.md §9](DEPLOY.md#9-claudes-environment-in-the-container).

| Variable | Default | Meaning |
|---|---|---|
| `GIT_AUTHOR_NAME` / `GIT_AUTHOR_EMAIL` | (empty) | Identity for Claude's commits (author and committer). |
| `GH_TOKEN` (or `GITHUB_TOKEN`) | (empty) | GitHub token for `gh` and git over HTTPS. SSH remotes on github.com are rewritten to HTTPS. Use a fine-grained token. |
| `CODEPORT_MISE_TOOLS` | `node@lts` | Toolchains installed with mise at start, kept in `CODEPORT_HOME/tools`. Empty installs none. |
| `APT_EXTRA` | (empty) | **build** Extra Ubuntu packages for the image, space-separated. |
| `ALLOW_SUDO` | `false` | Passwordless sudo for Claude in the container. |
| `DOCKER_CLI` | `false` | **build** Docker CLI in the image; set by `compose.docker.yml`. |
| `CODEPORT_DAEMON_MEMORY` / `CODEPORT_DAEMON_CPUS` | `0` (no limit) | Memory (e.g. `4g`) and CPU limits for the daemon and everything Claude runs. |

## Web terminal

See [DEPLOY.md §12](DEPLOY.md#12-web-terminal).

| Variable | Default | Meaning |
|---|---|---|
| `CODEPORT_TERMINAL` | `admins` | Who may open terminals: `off`, `admins`, or `editors` (editors and owners of the workspace, and admins). |
| `CODEPORT_MAX_TERMINALS` | `8` | Most terminals open at once on the server (4 per person). |
| `CODEPORT_TERMINAL_IDLE_MINUTES` | `60` | End a terminal that no browser has had open for this long. `0` keeps it until it exits or is closed. |
| `CODEPORT_TERMINAL_SHELL` | `/bin/bash` | The shell a terminal runs. |

## Data and operations

| Variable | Default | Meaning |
|---|---|---|
| `CODEPORT_BACKUP_INTERVAL_HOURS` | `24` | Hours between database backups; `0` turns them off. See [DEPLOY.md §7](DEPLOY.md#7-backups-and-restore). |
| `CODEPORT_BACKUP_KEEP` | `7` | Backups kept in `data/backups`. |
| `CODEPORT_PUSH` | `on` | Push notifications. `off` hides them in Account. See [DEPLOY.md §10](DEPLOY.md#10-push-notifications-and-the-app). |
| `CODEPORT_PUSH_SUBJECT` | `PUBLIC_URL` if HTTPS, else `mailto:codeport@localhost` | Contact sent to push services (`mailto:` or `https://`). |
| `CODEPORT_PUSH_HOSTS` | (empty) | Extra push service hosts to allow, comma-separated. Google, Mozilla, Apple and Microsoft are built in. |
| `CODEPORT_PUSH_REPLY_AFTER_SECS` | `60` | Notify about a finished reply only if it took at least this long; `0` = every reply. |
| `CODEPORT_PUSH_PERMISSION_AFTER_SECS` | `20` | Notify about a permission prompt still unanswered after this long; `0` = at once. |
| `RUST_LOG` | `info` | Daemon log level, e.g. `debug` or `info,codeport_daemon=debug`. |
| `CODEPORT_IMAGE_PREFIX` / `CODEPORT_TAG` | `codeport` / `latest` | Image names: local builds, or `ghcr.io/<owner>/codeport` with a release tag. |

## Optional compose files

| File | Adds |
|---|---|
| `compose.shared-network.yml` | Joins the web container to `CODEPORT_SHARED_NETWORK` and removes its host port. |
| `compose.docker.yml` | Docker CLI and the host Docker socket for Claude. Gives Claude root-equivalent control of the host. |
| `compose.dev.yml` | Development setup with live reload. Not for deployment. |
