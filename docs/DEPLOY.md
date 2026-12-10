# Deploying Codeport

Codeport ships as two images (`daemon`, `web`) and one `compose.yml`. Any Docker host works.
This guide covers plain `docker compose`, **Komodo** (v2), Cloudflare Tunnel, and GHCR.

> ⚠️ Codeport can run shell commands on your server through Claude Code. Read the security notes before exposing it.

## 1. Prerequisites (host)
- Linux with Docker Engine + Compose v2.
- Claude Code logged in for the host user once (`claude`, then `/login`). Codeport shares that user's `~/.claude`.
- The repos Claude may work in, under one parent folder (default `$HOME/workspace`).

## 2. Configuration
Copy `.env.example` to `.env` (or put the same keys in Komodo's *Environment*):

| Key | Example | Notes |
|---|---|---|
| `PUID` / `PGID` | `1000` | `id -u` / `id -g` of the host user that owns the repos and `~/.claude` |
| `HOST_HOME` | `/home/alice` | That user's home. Mounted paths must match the host exactly (see SPIKE.md §5) |
| `CODEPORT_HOME` | `/home/alice/.codeport` | Codeport's own files: `data/` (SQLite) and `tools/` (mise/npm/pip). Default `$HOST_HOME/.codeport` |
| `CODEPORT_PROJECTS_ROOT` | `/home/alice/workspace` | Folder mounted for Claude; the in-app allowlist narrows it further |
| `ACCESS_MODE` | `local` / `private` / `public` | `public` enforces secure cookies and 2FA |
| `PUBLIC_URL` | `https://codeport.example.com` | Required for `public` |
| `CODEPORT_WEB_BIND` / `CODEPORT_WEB_PORT` | `127.0.0.1` / `3000` | Host bind of the web UI. Use `0.0.0.0` for LAN access |
| `COMPOSE_PROFILES` | `tunnel` | Enables the `cloudflared` service |
| `CODEPORT_SHARED_NETWORK` | `proxy` | Existing Docker network to attach the web UI to, with `compose.shared-network.yml` (an existing tunnel connector or reverse proxy, §5) |
| `CLOUDFLARE_TUNNEL_TOKEN` | (secret) | From Cloudflare Zero Trust |
| `CODEPORT_IMAGE_PREFIX` / `CODEPORT_TAG` | `codeport` / `latest` | Local images, or `ghcr.io/<owner>/codeport` |
| `CLAUDE_VERSION`, `APT_EXTRA` | `2.1.340`, `postgresql-client` | Daemon build args |
| `TRUST_PROXY` | `cloudflare` | Header with the real client IP (rate limits, audit). Default `cloudflare` in public mode, otherwise `none` (the web container's address is used) |
| `CODEPORT_ADMIN_USERNAME` / `CODEPORT_ADMIN_PASSWORD` | `admin` / (secret) | First admin, created only when there are no users. Without a password, a temporary one is printed once in the daemon log |
| `CODEPORT_SESSION_IDLE_MINUTES` / `CODEPORT_SESSION_MAX_DAYS` | `720` / `14` | Sign-in idle timeout and absolute lifetime |
| `CODEPORT_SECRET_KEY` | (secret) | Encrypts 2FA secrets in the database. Default: generated into `$CODEPORT_HOME/data/secret.key` |
| `CF_ACCESS_TEAM_DOMAIN` / `CF_ACCESS_AUD` | `myteam.cloudflareaccess.com` / AUD tag | Optional: the daemon also verifies the Cloudflare Access JWT |

## 3. Plain docker compose
```sh
cp .env.example .env && $EDITOR .env
docker compose up -d --build
docker compose ps        # daemon and web should be "healthy"
```
Open `http://127.0.0.1:3000` (or your bind/port).

### First sign-in
On first start the daemon creates an admin account:
- With `CODEPORT_ADMIN_USERNAME`/`CODEPORT_ADMIN_PASSWORD` set, from those values. Remove the password from the environment afterwards.
- Otherwise `admin` with a **temporary password printed once** in the log: `docker compose logs daemon | grep "first admin"`. You must change it at first sign-in.

Then, in the web UI: **Admin → Folders** to allow a folder and pick projects, **Admin → Workspaces** to create a workspace and assign projects, **Admin → Users** to create accounts (each gets a temporary password to hand over).

### Account recovery (server CLI)
Run on the server; works while the daemon is running:
```sh
docker compose exec daemon codeport admin list
docker compose exec daemon codeport admin reset-password <username>   # prints a temporary password
docker compose exec daemon codeport admin reset-2fa <username>
docker compose exec daemon codeport admin unlock <username>
docker compose exec daemon codeport admin create <username> [--user] [--password-stdin]
```

## 4. Komodo (v2)

Two options. **A** is the simplest and needs no registry.

### Option A: build on the server from the repo (registry: local)
Create a **Stack**:

| Setting | Value |
|---|---|
| Server | your server |
| Source | Git repo `<owner>/codeport`, branch `master` |
| File paths | `compose.yml` |
| **Run build** (`run_build`) | ✅ (runs `docker compose build` before `up`) |
| **Webhook force deploy** (`webhook_force_deploy`) | ✅ (code changes don't change `compose.yml`, so "deploy if changed" would skip them) |
| Auto update / auto pull | ❌ (they track registry digests; locally built images have none) |
| Environment | contents of your `.env` (Komodo writes it next to `compose.yml`) |

Where things live: Komodo clones the repo into its own directory (on the Periphery root) only to run `docker compose`.
Codeport's data is **not** stored there: it goes to `CODEPORT_HOME` (default `~/.codeport`) on the host, because compose bind-mounts host paths through the Docker socket.

Secrets: create a Komodo **secret** variable (Settings → Variables, tick *secret*) and reference it in the environment as `[[CLOUDFLARE_TUNNEL_TOKEN]]`.

Auto-deploy on push: in the Stack's *Webhooks* section copy the **deploy** URL
(`https://<komodo-host>/listener/github/stack/<stack-name>/deploy`) and add it to GitHub → Settings → Webhooks:
content type `application/json`, secret = your Komodo webhook secret, event = *push*. Komodo only acts on pushes to the Stack's branch.

### Option B: Komodo Builds → GHCR, Stack pulls images
1. Settings → Providers: add a `ghcr.io` account (token with `write:packages`).
2. Create two **Builds**, `codeport-daemon` and `codeport-web`:

   | Setting | daemon | web |
   |---|---|---|
   | Repo / branch | `<owner>/codeport` / `master` | same |
   | Build path | `.` | `.` |
   | Dockerfile path | `docker/daemon.Dockerfile` | `docker/web.Dockerfile` |
   | Image name | `codeport-daemon` | `codeport-web` |
   | Image registry | `ghcr.io`, your account (and org, if any) | same |
   | Build args | `CLAUDE_VERSION=2.1.340`, `APT_EXTRA=` | none |

3. Stack as in Option A, but with **Run build ❌**, **Auto update ✅** (polls `:latest` digests), and the environment
   `CODEPORT_IMAGE_PREFIX=ghcr.io/<owner-lowercase>/codeport`.
4. Add each Build's webhook (`.../listener/github/build/<build-name>/build`) to GitHub. The Stack redeploys when it sees the new digest.
   For an immediate redeploy, use a Procedure: stage 1 `RunBuild` × 2, stage 2 `DeployStack`.

Alternatively, publish images with the GitHub Actions workflow `images.yml` (manual or on `v*` tags) and use only step 3.

### Resource Sync (optional)
`deploy/komodo/codeport.toml` declares the Option A stack (plus Option B builds, commented out) for Komodo's *Resource Sync*.
Field names follow the Komodo v2 docs. Check them against your Komodo version before syncing.

## 5. Cloudflare Tunnel (public access)
1. Cloudflare Zero Trust → Networks → Tunnels → *Create tunnel* (cloudflared). Copy the token.
2. Public hostname: `codeport.example.com` → service `http://web:3000`.
3. Set `COMPOSE_PROFILES=tunnel`, `CLOUDFLARE_TUNNEL_TOKEN=[[CLOUDFLARE_TUNNEL_TOKEN]]`, `ACCESS_MODE=public`, `PUBLIC_URL=https://codeport.example.com`, and keep `CODEPORT_WEB_BIND=127.0.0.1`.
4. Strongly recommended: a **Cloudflare Access** policy on the hostname (email OTP / SSO) and a WAF rate limit on `/api/auth/*`. With Access in place, set `CF_ACCESS_TEAM_DOMAIN` and `CF_ACCESS_AUD` (the application's *Audience tag*) so the daemon rejects any request that did not pass Access.

> Live chat uses Server-Sent Events on `/api/sessions/:id/events`, which go through the web app like every other API call: no extra ingress rule is needed.

### Using a `cloudflared` (or reverse proxy) you already run
If a tunnel connector already runs on the host in its own Docker network, attach Codeport's web container to that network instead of starting a second connector:

1. Add `compose.shared-network.yml` to the stack: `docker compose -f compose.yml -f compose.shared-network.yml up -d` (in Komodo: *File paths* `compose.yml`, `compose.shared-network.yml`).
2. Set `CODEPORT_SHARED_NETWORK` to the existing network's name (`docker network ls`; `docker inspect cloudflared` shows which one the connector uses). Leave `COMPOSE_PROFILES` unset so the bundled `cloudflared` doesn't start.
3. In the existing tunnel, add a public hostname → service `http://codeport-web:3000`. Use `codeport-web`, not `web`: other stacks on a shared network may also have a service called `web`. The container itself is also named `codeport-web` (change it with `CODEPORT_WEB_CONTAINER_NAME`, e.g. when running two Codeport stacks on one host).
4. Set `ACCESS_MODE=public` and `PUBLIC_URL` as in step 3 above. Only the web container joins the shared network, and it no longer publishes a port on the host (`CODEPORT_WEB_BIND`/`CODEPORT_WEB_PORT` are ignored): the proxy reaches it over the network. The daemon stays on Codeport's private network.

## 6. Security checklist
- [ ] The daemon has **no** published port (default).
- [ ] `ACCESS_MODE=public` behind the tunnel, with 2FA for all users (enforced in public mode).
- [ ] `CODEPORT_ADMIN_PASSWORD` removed from the environment after the first start.
- [ ] Optional: Cloudflare Access + `CF_ACCESS_TEAM_DOMAIN`/`CF_ACCESS_AUD`.
- [ ] Only the folders Claude needs are under `CODEPORT_PROJECTS_ROOT`.
- [ ] `ALLOW_SUDO=false` (default) and no Docker socket mounted into the daemon.
- [ ] Back up `~/.codeport/data` (SQLite **and** `secret.key`; without the key, 2FA must be reset for every user).

## 7. Upgrading
- Option A: push to `master` (webhook), or *Deploy* in Komodo.
- Option B / plain compose: `docker compose pull && docker compose up -d`.
- Bump `CLAUDE_VERSION` to the version on the host (`claude --version`), so both write compatible session files.

## 8. Toolchains for Claude
Claude runs commands (builds, tests, linters) inside the daemon container, as the host user, with no root. Three ways to give it the tools a project needs:

| Need | How | Kept across redeploys |
|---|---|---|
| Language runtimes (Node, Python, Go, Rust, …) | **mise**, in user space: a project's `mise.toml` / `.tool-versions`, or `mise use -g node@22`. Installs go to `$CODEPORT_HOME/tools/mise` | ✅ |
| Global npm / pip tools | `npm i -g …` and `pip install --user …` go to `$CODEPORT_HOME/tools/{npm,python}` (already on `PATH`) | ✅ |
| System packages (`apt`) | `APT_EXTRA="postgresql-client graphviz"` (build arg), then rebuild the daemon image | ✅ (in the image) |
| One-off system changes | `ALLOW_SUDO=true` gives the user passwordless `sudo` in the container. Off by default; everything installed this way is lost on the next deploy, and it lets Claude change the container freely | ❌ |

Notes:
- The container has `git`, `curl`, `jq`, `ripgrep`, `unzip`, `xz`, `zstd` and build basics.
- Commands run with the host user's home (`HOST_HOME`), so the user's git config and SSH config in that folder apply. Keep the Docker socket out of the container.
- Background tasks with **Separate worktree** need the project folder to be a git repository's top folder with at least one commit. Worktrees go to `<project>/.codeport/worktrees/task-<id>` (git-ignored through `.git/info/exclude`) on branch `codeport/task-<id>`. Removing a worktree from the Tasks board keeps the branch.
