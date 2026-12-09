# P0 Spike — Driving Claude Code from a container

**Date:** 2026-12-09 · **CLI version:** 2.1.340 · **Image:** ubuntu:24.04
Goal: de-risk the unknowns in [DESIGN.md](DESIGN.md) before writing the daemon.
Fixtures (sanitized): `spike/fixtures-clean/*.jsonl`, to be moved to `daemon/crates/claude/tests/fixtures/`.

## Summary

| # | Question | Result |
|---|---|---|
| 1 | Can the CLI run in an Ubuntu container as the host user? | ✅ Pinned binary from the official release bucket, sha256-verified, uid 1000, `HOME=$HOST_HOME` |
| 2 | Does the host's login work inside the container? | ✅ via the mounted `~/.claude` (`.credentials.json`) |
| 3 | Can we answer permission prompts programmatically? | ✅ **only with `--permission-prompt-tool stdio`** |
| 4 | Is `acceptEdits` safe as a default? | ⚠️ It auto-approves simple file commands such as `rm` inside cwd. Fixed with `permissions.ask` rules |
| 5 | Resume host ⇄ container? | ✅ both directions (identical absolute paths) |
| 6 | Can `~/.claude.json` be bind-mounted as a single file? | ❌ **No.** The CLI replaces it atomically, so the container keeps a stale inode. Use `CLAUDE_CONFIG_DIR` |
| 7 | Use `claude --bg` for background tasks? | ❌ **Not a good fit.** TUI-only prompts, ANSI logs, needs folder trust, container PIDs leak to the host |

## 1. Image
```dockerfile
base="https://downloads.claude.ai/claude-code-releases/${CLAUDE_VERSION}"
sum=$(curl -fsSL "$base/manifest.json" | jq -r '.platforms["linux-x64"].checksum')
curl -fsSL -o /usr/local/bin/claude "$base/linux-x64/claude"
echo "$sum  /usr/local/bin/claude" | sha256sum -c -
```
Env: `DISABLE_AUTOUPDATER=1`. Remove Ubuntu's default `ubuntu` user (uid 1000) and create one with `PUID/PGID` and home `HOST_HOME`.

## 2. Process invocation (what the daemon must run)
```
claude -p
  --input-format stream-json --output-format stream-json
  --include-partial-messages --verbose
  --permission-prompt-tool stdio          # REQUIRED, otherwise prompts are auto-denied
  --permission-mode <acceptEdits|manual|plan|auto|dontAsk>
  --settings <generated-per-session.json> # ask/deny rules, attribution, etc.
  [--resume <session-id>] [--model ...] [--max-budget-usd ...]
```
Without `--permission-prompt-tool stdio`, `--permission-prompts host` has no host to ask: the tool fails with `"This command requires approval"` and a `system/permission_denied` event is emitted.

## 3. Protocol (stdin/stdout, one JSON object per line)

### Host → CLI
| Message | Shape |
|---|---|
| initialize (send first) | `{"type":"control_request","request_id":"<id>","request":{"subtype":"initialize","hooks":null}}` |
| user turn | `{"type":"user","session_id":"","parent_tool_use_id":null,"message":{"role":"user","content":"..."}}` |
| interrupt | `{"type":"control_request","request_id":"<id>","request":{"subtype":"interrupt"}}` |
| permission answer: allow | `{"type":"control_response","response":{"subtype":"success","request_id":"<req>","response":{"behavior":"allow","updatedInput":{...}}}}` |
| permission answer: deny | `... "response":{"behavior":"deny","message":"<reason shown to Claude>"}` |

### CLI → host
| `type` / `subtype` | Notes |
|---|---|
| `control_response` (initialize) | lists commands, agents, models, output styles… |
| `control_request` / `can_use_tool` | `request_id`, `request.{tool_name, display_name, input, description, decision_reason, decision_reason_type, permission_suggestions[], tool_use_id}` |
| `system/init` | at **each turn**: `session_id`, `cwd`, `model`, `permissionMode`, `tools[]`, `mcp_servers[]`, `claude_code_version`… |
| `system/status` | e.g. `status: "requesting"` |
| `system/thinking_tokens` | progress estimate while thinking |
| `system/permission_denied` | a tool was denied without asking |
| `stream_event` | raw API stream: `message_start`, `content_block_start/delta/stop`, `message_delta`, `message_stop` (with `--include-partial-messages`) |
| `assistant` | full assistant message (text / `tool_use` blocks) |
| `user` | `tool_result` blocks |
| `rate_limit_event` | plan rate-limit info → show in UI |
| `result/success` | per turn: `result`, `total_cost_usd`, `usage`, `modelUsage`, `duration_ms`, `num_turns`, `permission_denials[]`, `stop_reason` |
| `result/error_during_execution` | after an interrupt (`is_error: true`) |
| interrupt ack | `control_response` with `{"still_queued":[]}` |

The parser must ignore unknown `type`/`subtype` values (there are many fields beyond those listed).

## 4. Permissions
- `manual`: every edit and command prompts.
- `acceptEdits`: edits are auto-accepted, **and so are simple filesystem commands in cwd (`rm calc.py` ran without a prompt)**. Other Bash commands prompt.
- Fix (verified): a settings file with
  `{"permissions":{"ask":["Bash(rm *)","Bash(mv *)","Bash(git push *)"]}}`
  makes those prompt even in `acceptEdits`, and deny keeps the file.
- `permission_suggestions` gives a ready-made "always allow" rule we can offer as a button.

## 5. Shared config: do not single-file-mount `~/.claude.json`
The host CLI replaces `~/.claude.json` atomically (new inode). A file bind mount pins the old inode, so the container sees a stale config (e.g. missing folder trust) and its own writes are orphaned. Observed: host inode `…852` vs container inode `…848`.

**Fix (verified):** mount only the directory `~/.claude` and set `CLAUDE_CONFIG_DIR=$HOST_HOME/.claude` in the container.
- Transcripts, credentials and file history stay shared (same dir).
- The container's config file becomes `~/.claude/.claude.json` (separate from the host's `~/.claude.json`, persisted on the host). The CLI seeds it from its own backups on first run.
- Folder trust for the container lives in that file. The daemon writes `projects[<path>].hasTrustDialogAccepted=true` for admin-allowlisted folders (atomic replace), since allowlisting is the admin's trust decision.

## 6. Background sessions (`claude --bg`)
Works in the container, but it's a poor fit for Codeport:
- It needs folder trust (`-p` does not).
- It's an **interactive TUI** session: `claude logs` returns ANSI screen output, and permission prompts can only be answered via `claude attach`.
- It creates a git worktree automatically (good).
- Its registry `~/.claude/sessions/<pid>.json` is shared with the host, but the PID is a **container** PID, so the host's `claude agents` lists it with no PID.
- `claude rm` refuses to delete a worktree with uncommitted changes (good default).

**Decision:** the TaskRunner runs tasks as headless `claude -p` stream-json processes (same as chat, structured events, prompts routed to the UI), each in its own git worktree created by the daemon. Mount a `tmpfs` over `$HOST_HOME/.claude/sessions` in the container so container PIDs never reach the host's registry.

## 7. Other notes
- The model added a `Co-Authored-By` trailer to a commit by default. The per-workspace generated settings should expose attribution on/off.
- `result` events carry everything needed for the usage panel (cost, tokens per model, durations).
- `system/init` is emitted every turn; it can refresh session metadata (model, mode, cwd).

## Not done / follow-ups
- `CLAUDE_CODE_OAUTH_TOKEN` fallback (`claude setup-token`, needs the owner to run it): optional; shared credentials work.
- `--worktree` in `-p` mode, and daemon-created worktrees: test in P3/P4.
- Concurrent OAuth token refresh by host and container processes: watch for it in P3 soak testing.
