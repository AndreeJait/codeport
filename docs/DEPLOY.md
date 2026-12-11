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
4. Strongly recommended: Cloudflare Access and a WAF rate limit (below).

### Cloudflare Access (recommended)
Access puts a Cloudflare sign-in (email code or your SSO) in front of the hostname, so only people you list reach Codeport's login page at all.
1. Zero Trust → Access → Applications → *Add an application* → *Self-hosted*. Application domain: your Codeport hostname.
2. Add a policy, e.g. *Allow* with *Emails* (each person) or *Emails ending in* (your domain). Use a session duration that suits you, e.g. 24 hours.
3. Open the application's *Overview* and copy the **Application Audience (AUD) tag**. Your team domain is `<team>.cloudflareaccess.com`; Zero Trust → Settings shows it.
4. Set `CF_ACCESS_TEAM_DOMAIN` and `CF_ACCESS_AUD` and redeploy. The daemon then also checks the Access token on every API request, so nothing that skipped Access (another container on a shared network, a misrouted hostname) gets in.

Codeport's own accounts and 2FA still apply behind Access.

### WAF rate limit on sign-in (recommended)
Codeport rate-limits sign-in itself and locks accounts after repeated failures. A Cloudflare rule stops floods before they reach the server:
1. Your domain → Security → WAF → *Rate limiting rules* → *Create rule*.
2. *If incoming requests match*: Hostname equals your Codeport hostname **and** URI Path starts with `/api/auth/`.
3. Count by IP. Use a small budget over the longest period your plan offers, for example 10 requests per minute (the Free plan only offers 10 seconds: use 5 requests per 10 seconds).
4. Action: *Block*, for as long as your plan allows.

### Live chat
Live chat uses Server-Sent Events on `/api/sessions/:id/events`, which go through the web app like every other API call: no extra ingress rule is needed.

### Using a `cloudflared` (or reverse proxy) you already run
If a tunnel connector already runs on the host in its own Docker network, attach Codeport's web container to that network instead of starting a second connector:

1. Add `compose.shared-network.yml` to the stack: `docker compose -f compose.yml -f compose.shared-network.yml up -d` (in Komodo: *File paths* `compose.yml`, `compose.shared-network.yml`).
2. Set `CODEPORT_SHARED_NETWORK` to the existing network's name (`docker network ls`; `docker inspect cloudflared` shows which one the connector uses). Leave `COMPOSE_PROFILES` unset so the bundled `cloudflared` doesn't start.
3. In the existing tunnel, add a public hostname → service `http://codeport-web:3000`. Use `codeport-web`, not `web`: other stacks on a shared network may also have a service called `web`. The container itself is also named `codeport-web` (change it with `CODEPORT_WEB_CONTAINER_NAME`, e.g. when running two Codeport stacks on one host).
4. Set `ACCESS_MODE=public` and `PUBLIC_URL` as in step 3 above. Only the web container joins the shared network, and it no longer publishes a port on the host (`CODEPORT_WEB_BIND`/`CODEPORT_WEB_PORT` are ignored): the proxy reaches it over the network. The daemon stays on Codeport's private network.

## 6. Security checklist
**Trust model.** Claude runs commands as the container user (`PUID`), and its shell is not limited to the project folder. Anyone who can approve a permission prompt (editors and owners), or who starts a session in `auto`/`bypassPermissions` mode, can have it run any command that user can. That includes:
- reading or changing Codeport's own database and `secret.key`, for example to make themselves an admin;
- reading `~/.claude` (Claude credentials) and `GH_TOKEN`;
- anything mounted into the container.

Give the **editor** role only to people you would give a shell on the server. Viewers cannot run anything: they only read sessions, files (no secret-looking files) and diffs.

- [ ] The daemon has **no** published port (default).
- [ ] `ACCESS_MODE=public` behind the tunnel, with 2FA for all users (enforced in public mode).
- [ ] `CODEPORT_ADMIN_PASSWORD` removed from the environment after the first start.
- [ ] Optional: Cloudflare Access + `CF_ACCESS_TEAM_DOMAIN`/`CF_ACCESS_AUD`.
- [ ] Only the folders Claude needs are under `CODEPORT_PROJECTS_ROOT`.
- [ ] `ALLOW_SUDO=false` (default) and no Docker socket mounted into the daemon (`compose.docker.yml` not used) unless every editor is trusted with root on the host.
- [ ] `GH_TOKEN`, if set, is a fine-grained token limited to the repositories Claude may push to.
- [ ] `CODEPORT_TERMINAL` is `admins` (default) or `off`, unless every editor may have a shell (see §12).
- [ ] Webhooks use `acceptEdits` or stricter, and their tokens live only in the calling tool (see §11).
- [ ] Off-host copies of `~/.codeport/data/backups` **and** `~/.codeport/data/secret.key` (see §7).

## 7. Backups and restore
The daemon backs up its SQLite database once a day while it runs, using SQLite's `VACUUM INTO`. The copies are complete and consistent and go to `~/.codeport/data/backups/codeport-YYYYMMDD-HHMMSS.db` (UTC), and the newest 7 are kept. Set `CODEPORT_BACKUP_INTERVAL_HOURS` (`0` turns it off) and `CODEPORT_BACKUP_KEEP` to change this.

What a backup covers: users, workspaces, members, folders, audit log, tasks and usage costs. Session transcripts stay in `~/.claude`; back that up separately if you need it.

**The key is not in the backup.** 2FA secrets are encrypted with `~/.codeport/data/secret.key` (or `CODEPORT_SECRET_KEY`). Keep a copy of the key next to your off-host backups; without it, every user has to set up 2FA again. A backup plus the key gives the holder password hashes and 2FA secrets, so store them like other credentials.

**Back up now** (for example before an upgrade):
```sh
docker compose exec daemon codeport backup
# or to a file of your choice (inside the container; data/ is ~/.codeport/data on the host):
docker compose exec daemon codeport backup --to /var/lib/codeport/data/backups/before-upgrade.db
```
With Komodo, use `docker exec <daemon container> codeport backup` (`docker ps` shows the name).

**Off-host copies:** copy `~/.codeport/data/backups/` and `secret.key` with your usual tool (restic, borg, rsync to a NAS, …). Don't copy the live `codeport.db` while the daemon runs; use the backup files.

**Restore:**
1. Stop the stack: `docker compose down`, or *Stop* in Komodo.
2. Move the current database aside:
   `mv ~/.codeport/data/codeport.db ~/.codeport/data/codeport.db.old`, and delete `codeport.db-wal` and `codeport.db-shm` if present.
3. Copy the backup in: `cp ~/.codeport/data/backups/codeport-<time>.db ~/.codeport/data/codeport.db`, then `chmod 600 ~/.codeport/data/codeport.db`.
4. Make sure `secret.key` is the one from the time of the backup.
5. Start the stack. Newer migrations are applied at start. Everyone is signed out of sessions created after the backup.

## 8. Upgrading
- Option A: push to `master` (webhook), or *Deploy* in Komodo.
- Option B / plain compose: `docker compose pull && docker compose up -d`.
- Bump `CLAUDE_VERSION` to the version on the host (`claude --version`), so both write compatible session files.

## 9. Claude's environment in the container
Claude runs in the daemon container as the host user (`PUID`/`PGID`, `HOME=$HOST_HOME`), with no root. Only three host folders are mounted, at the same paths as on the host: `~/.claude`, `CODEPORT_PROJECTS_ROOT` and `CODEPORT_HOME`. Nothing else from the host home (`~/.gitconfig`, `~/.ssh`, `~/.config`) is visible.

Codeport's own settings and secrets (`CODEPORT_*`, `CF_ACCESS_*`, `CLOUDFLARE_*`, `PUBLIC_URL`, …) are removed from the environment of every `claude` process.

### Tools
| Need | How | Kept across redeploys |
|---|---|---|
| Language runtimes (Node, Python, Go, Rust, …) | **mise**, in user space. `CODEPORT_MISE_TOOLS` (default `node@lts`) is installed on start; projects can add their own with `mise.toml` / `.tool-versions`. Installs go to `$CODEPORT_HOME/tools/mise` | ✅ |
| Global npm / pip tools | `npm i -g …` and `pip install --user …` go to `$CODEPORT_HOME/tools/{npm,python}` (already on `PATH`) | ✅ |
| System packages (`apt`) | `APT_EXTRA="postgresql-client graphviz"` (build arg), then rebuild the daemon image | ✅ (in the image) |
| One-off system changes | `ALLOW_SUDO=true` gives the user passwordless `sudo` in the container. Off by default; everything installed this way is lost on the next deploy | ❌ |

Always available: `git`, `gh`, `curl`, `jq`, `ripgrep`, `python3`, `unzip`, `xz`, `zstd`, `openssh-client` and build basics.

### Git commits and GitHub
- **Identity:** set `GIT_AUTHOR_NAME` and `GIT_AUTHOR_EMAIL` (the committer defaults to the author). Without them, `git commit` fails with "Please tell me who you are".
- **GitHub:** set `GH_TOKEN` (or `GITHUB_TOKEN`). `gh` uses it directly, and git uses it for `https://github.com/…`. Remotes like `git@github.com:owner/repo` are rewritten to HTTPS, since no SSH keys are mounted. The token is read from the environment when git asks for it, so it is never written into a git config file.
- Use a **fine-grained token** limited to the repositories Claude may push to, with only the permissions it needs (e.g. *Contents: read/write*, *Pull requests: read/write*). Store it as a Komodo **secret** variable and reference it: `GH_TOKEN=[[GITHUB_TOKEN]]`.
- Workspace ask rules apply: by default `git push` asks for permission first.

### Services on the host
`host.docker.internal` points to the host. Claude can reach a host service at `host.docker.internal:<port>` if the service listens on `0.0.0.0` or the Docker bridge address (usually `172.17.0.1`). A service bound to `127.0.0.1` on the host can't be reached from any container.

### Docker (opt-in, root-equivalent)
`compose.docker.yml` mounts the host's Docker socket and builds the image with the Docker CLI and compose plugin (`DOCKER_CLI=true`), so Claude can run `docker` and `docker compose` (for example a project's test database). The entrypoint adds the user to the socket's group.

**Access to the Docker socket is root on the host.** Every editor in every workspace can then take over the server. Enable it only on a single-user or fully trusted setup:

```sh
docker compose -f compose.yml -f compose.docker.yml up -d --build
```

In Komodo, add `compose.docker.yml` to *File paths*. Project paths are the same on the host and in the container, so bind mounts in a project's compose file work.

### MCP servers and `~/.claude.json`
The host's `~/.claude.json` is not mounted (a single-file mount goes stale when the CLI rewrites it, docs/SPIKE.md §5). The container keeps its own config in `~/.claude/.claude.json`, so MCP servers added on the host with the default scope don't appear in Codeport sessions. Instead:
- put them in the project's `.mcp.json` (shared with everyone using the repo), or
- add them for the container: `docker exec -it -u <PUID> codeport-daemon-1 claude mcp add --scope user …`.

Settings in `~/.claude/settings.json`, skills, agents and plugins in `~/.claude` are shared. Hooks or status lines that call programs only installed on the host fail in the container.

### Claude Code version
The CLI is part of the image (`CLAUDE_VERSION`, auto-update off). Keep it at the host's `claude --version` and rebuild after changing it. `latest` and `stable` also work, but Docker caches the build, so they only refresh when the build cache is cleared.

### Resources and restarts
- `CODEPORT_DAEMON_MEMORY` / `CODEPORT_DAEMON_CPUS` limit the daemon container and everything Claude runs in it (default: no limit).
- `CODEPORT_MAX_LIVE_SESSIONS` (default 8) caps running `claude` processes; workspaces can set a lower cap.
- A redeploy or restart stops every running `claude` process. Conversations stay and continue with the next message; tasks that were running are marked failed.

### Task worktrees
Background tasks with **Separate worktree** need the project folder to be a git repository's top folder with at least one commit. Worktrees go to `<project>/.codeport/worktrees/task-<id>` (git-ignored through `.git/info/exclude`) on branch `codeport/task-<id>`. Removing a worktree from the Tasks board keeps the branch.

## 10. Push notifications and the app
Codeport can notify your phone or computer when a task ends, when Claude waits for a permission answer, and when a long reply finishes, even with no tab open. Each person turns it on per device in **Account → Notifications**, and chooses which events they want.

- **What is sent:** the event, the project name and the tool name (for example "Allow Bash? · api"). Never prompts, commands or output: notifications show on lock screens. Messages are end-to-end encrypted to the browser (RFC 8291); the push service only relays them.
- **Who gets what:** tasks notify the person who queued them; permission prompts and replies notify whoever sent the last prompt. People removed from the workspace, or disabled, get nothing. Signing out of a device (or "sign out other devices", or a password change) stops its notifications.
- **When:** a permission prompt is announced only if nobody answered within 20 s, and a reply only if it took at least 60 s, so whoever watches the chat is not pinged (see `CODEPORT_PUSH_*` in [CONFIGURATION.md](CONFIGURATION.md)).
- **Requirements:** HTTPS (or `localhost`) and outbound internet from the daemon to the push services. The daemon only POSTs to known push services (Google, Mozilla, Apple, Microsoft); add others with `CODEPORT_PUSH_HOSTS`.
- **iPhone and iPad (iOS 16.4+):** push only works in the installed app. Open Codeport in Safari, tap Share → **Add to Home Screen**, open it from the home screen, then turn notifications on there. Android and desktop Chrome/Edge also offer **Install app**.
- **With Cloudflare Access:** browsers fetch the app manifest without cookies. Add a second Access application (or policy) with action **Bypass** for the paths `/manifest.webmanifest` and `/icons/*` on your hostname, or installing the app may fail. These files contain nothing private.
- **Keys:** the daemon creates its push key on first start and stores it encrypted with `secret.key`. If `secret.key` is lost, a new push key is created and every device has to turn notifications on again.


## 11. Schedules and webhooks
Each workspace's **Automation** tab starts background tasks without anyone clicking *New task*. Both kinds queue an ordinary task (same queue, worktree, permission mode, budget and notifications as one you start by hand), and you see it on the Tasks board labelled *Scheduled: …* or *Webhook: …*.

**Who it runs as.** A schedule or webhook runs as the person who created it. On every run Codeport checks again that this person is still active and still an editor or owner of the workspace (or an admin), that the project is still assigned and that its folder is still allowed. If not, the run is skipped and the reason is shown. Editors and owners can create them; the creator and workspace owners can edit or delete them.

### Schedules
- **When:** a standard 5-field cron expression (`minute hour day-of-month month day-of-week`, e.g. `0 9 * * 1-5`) or an alias like `@daily`, in an IANA timezone (e.g. `Europe/Berlin`; the dialog defaults to your browser's). Runs must be at least 5 minutes apart. The dialog shows the next runs as you type.
- **Missed runs:** if the server was down, all missed runs become one run when it is back; the next run is then counted from that moment.
- **No pile-up:** a run is skipped while the schedule's previous task is still queued or running.
- **Run now** queues a run straight away, with the same checks.

### Webhooks
A webhook gives another tool (n8n, CI, a script) a URL and a secret token to start a task.

```sh
curl -X POST https://codeport.example.com/api/hooks/<id> \
  -H 'Authorization: Bearer cpwh_…' \
  -H 'Content-Type: application/json' \
  -d '{"input": "Issue #42: login button does nothing on Safari", "callback_url": "https://n8n.example.com/webhook/codeport"}'
```

- **Body** (all optional): `input` (text for the prompt), `title` (task title), `callback_url` (see below). An empty body runs the prompt template as it is.
- **Prompt:** `{{input}}` in the webhook's prompt template is replaced by the input; without it, the input is added after the template; with no template, the input is the whole prompt.
- **Reply:** `202` with `task_id` and a `status_url` (`GET`, same token) to poll. Errors: `401` wrong token, `403` webhook disabled, `429` too many runs queued or running (*Most runs at once*, default 3) or too many failed tokens from one IP, `409` the run-as checks failed.
- **Callback:** if `callback_url` is given, Codeport POSTs the outcome as JSON (`id`, `status`, `result` with Claude's final reply, `error`, `cost_usd`, `branch`, `session_id` and timestamps; the same as the status URL returns) when the task ends, with the headers `X-Codeport-Webhook` and `X-Codeport-Task`. Up to 3 attempts, no redirects followed.
- **Token:** shown once when you create the webhook or *Rotate token*; Codeport keeps only a hash. Store it in your tool's credentials (in n8n: an HTTP Request node with *Header Auth* `Authorization: Bearer …`).
- **n8n example:** a *Webhook* or *Schedule* trigger → *HTTP Request* (POST, URL and header as above, JSON body `{"input": "{{ $json.body.text }}"}`) → optionally a second n8n *Webhook* node as the `callback_url` to continue the workflow when Claude is done.

**Security.** Whoever holds the token decides what Claude reads, so treat webhook input like any untrusted text: it can try to talk Claude into running commands. Keep webhooks on `acceptEdits` or a stricter mode (permission prompts then wait for a person), use a worktree, give them their own budget, and rotate the token if it leaks.

**With Cloudflare Access:** webhook calls carry no Access cookie. Either add an Access application with action **Bypass** for the path `/api/hooks/*` (the webhook token is then the only check, and the daemon skips its Access-token check for that path), or give the calling tool an Access **service token** and allow it in a *Service Auth* policy. The WAF rule from §5 does not cover `/api/hooks/`; add a similar rate limit there if the hostname is public.

## 12. Web terminal
The **Terminal** tab of a project opens a real terminal in the browser, in the project's folder: a **Shell**, or an interactive **Claude** (Claude's own interface, with the workspace's permission mode and rules). A stopped session can also be continued in Claude's interface with **Terminal** on the session page (`claude --resume`).

- **It keeps running** when you close the page. Reopen it from the Terminal tab on any device; the last output (256 KB) is replayed. A terminal nobody has had open for `CODEPORT_TERMINAL_IDLE_MINUTES` (default 60) is ended, and so is everything at shutdown or redeploy.
- **It is private:** only the person who opened it can see or type into it, admins included. Opening and closing are audited (`terminal.open`, `terminal.close`); what is typed is not recorded.
- **Who may open one** (`CODEPORT_TERMINAL`): `admins` (default), `editors` (editors and owners of the workspace, and admins) or `off`. Access is checked again every 30 seconds while a terminal is open: removing someone from the workspace, disabling them, or unassigning the project closes their terminals.
- **A session is in one place at a time:** a session running in Codeport can't be resumed in a terminal (stop it first), and Codeport won't start a session that a terminal has resumed until the terminal is closed.
- **Limits:** 4 terminals per person and `CODEPORT_MAX_TERMINALS` (default 8) on the server.

**Security.** A terminal is a full shell as the container user (`PUID`), with no permission prompts in between: the same power the trust model in §6 gives editors through Claude, but direct. Keep `CODEPORT_TERMINAL=admins` unless every editor is someone you would give SSH access, and use `off` if you don't need it. Like live chat, the terminal uses Server-Sent Events plus small POSTs through the web app, so it works through Cloudflare Tunnel and Access without extra rules.
