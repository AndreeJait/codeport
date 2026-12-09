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
| `CLOUDFLARE_TUNNEL_TOKEN` | (secret) | From Cloudflare Zero Trust |
| `CODEPORT_IMAGE_PREFIX` / `CODEPORT_TAG` | `codeport` / `latest` | Local images, or `ghcr.io/<owner>/codeport` |
| `CLAUDE_VERSION`, `APT_EXTRA` | `2.1.340`, `postgresql-client` | Daemon build args |

## 3. Plain docker compose
```sh
cp .env.example .env && $EDITOR .env
docker compose up -d --build
docker compose ps        # daemon and web should be "healthy"
```
Open `http://127.0.0.1:3000` (or your bind/port).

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
4. Strongly recommended: a **Cloudflare Access** policy on the hostname (email OTP / SSO) and a WAF rate limit on `/api/auth/*`.

> WebSockets (live chat, from P3) will be routed by an extra ingress rule `/ws/*` → `http://daemon:8787`. This doc will be updated when that lands.

## 6. Security checklist
- [ ] The daemon has **no** published port (default).
- [ ] `ACCESS_MODE=public` behind the tunnel, with 2FA for all users.
- [ ] Only the folders Claude needs are under `CODEPORT_PROJECTS_ROOT`.
- [ ] `ALLOW_SUDO=false` (default) and no Docker socket mounted into the daemon.
- [ ] Back up `~/.codeport/data` (SQLite).

## 7. Upgrading
- Option A: push to `master` (webhook), or *Deploy* in Komodo.
- Option B / plain compose: `docker compose pull && docker compose up -d`.
- Bump `CLAUDE_VERSION` to the version on the host (`claude --version`), so both write compatible session files.
