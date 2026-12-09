# Contributing to Codeport

Thanks for your interest! Codeport is early (design phase); the best way to help right now is to discuss the design in issues.

## Ground rules
- Read [docs/DESIGN.md](docs/DESIGN.md) and [AGENTS.md](AGENTS.md) first. AGENTS.md rules apply to humans too.
- For anything bigger than a small fix, **open an issue first** so we agree on the approach.
- Be kind and constructive.

## Development
Everything runs in Docker; you don't need Rust or Node installed on your machine.

**Daemon (Rust):** `scripts/cargo.sh` runs cargo in a container (it builds `docker/rust-dev.Dockerfile` once, and caches crates in `~/.cache/codeport`):
```sh
scripts/cargo.sh fmt --all -- --check
scripts/cargo.sh clippy --all-targets -- -D warnings
scripts/cargo.sh test
```
Config env vars: `CODEPORT_BIND` (default `0.0.0.0:8787`), `CODEPORT_LOG_FORMAT` (`pretty`|`json`), `RUST_LOG`.

**Web (Next.js):** `scripts/node.sh` runs node/pnpm in a container, in `web/` by default:
```sh
scripts/node.sh pnpm install
scripts/node.sh pnpm lint
scripts/node.sh pnpm typecheck
scripts/node.sh pnpm build
```
Config env var: `CODEPORT_DAEMON_URL` (default `http://daemon:8787`), read at request time.

**Full dev loop (hot reload for both):**
```sh
cp .env.example .env        # set PUID, PGID, HOST_HOME (id -u; id -g; echo $HOME)
docker compose -f compose.dev.yml up --build
```
- Web: http://127.0.0.1:3000 (`next dev`), daemon recompiles and restarts on `.rs`/`.toml` changes (watchexec).
- The first daemon build takes a few minutes; the cargo cache persists in the `dev-tools` volume.
- `docker compose -f compose.dev.yml down` keeps caches; add `-v` to wipe them.

## Pull requests
1. Fork the repo and create a branch from `master` (`feat/...`, `fix/...`, `docs/...`).
2. Keep PRs focused; one change per PR.
3. Use [Conventional Commits](https://www.conventionalcommits.org/) for commit messages, e.g. `feat(daemon): add session index`.
4. Add or update tests and docs where relevant.
5. Do not add `Co-Authored-By` trailers or AI-attribution lines to commits or PR descriptions.
6. Never commit secrets, `.env` files, or personal paths/usernames; use config with defaults in `.env.example`.

## Security issues
Please **do not** open a public issue for vulnerabilities; see [SECURITY.md](SECURITY.md).

## License
By contributing, you agree that your contributions are licensed under the [Apache License 2.0](LICENSE).
