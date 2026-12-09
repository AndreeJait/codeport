# Claude Code transcripts

How Codeport reads Claude Code's session history. Parser: `daemon/crates/claude/src/transcript.rs`.
Observed with CLI 2.1.340. The format is undocumented and changes between versions, so the parser is **tolerant**:
unknown record types, block types and fields are ignored, and lines that are not JSON objects are skipped and counted.

## Location
`$CLAUDE_CONFIG_DIR/projects/<cwd-slug>/<session-id>.jsonl`, where `<cwd-slug>` is the working directory with
every non-alphanumeric character replaced by `-` (e.g. `/srv/projects/demo` → `-srv-projects-demo`).
Because the slug is lossy, the real `cwd` is read from the records, not derived from the folder name.

A session folder `<session-id>/` next to the file may hold `subagents/agent-*.jsonl` (subagent transcripts) and
other CLI state. Codeport ignores it for now.

## Records (one JSON object per line)

| `type` | Used for |
|---|---|
| `user` | A prompt (`message.content` string or blocks) or tool results (`tool_result` blocks). `isMeta: true` = injected context, hidden |
| `assistant` | One content block per record while streaming; records of one API message share `message.id` and are merged |
| `system` | CLI notices: `subtype` `turn_duration`, `api_error`, `local_command`, `compact_boundary`, `informational`, … |
| `attachment` | Context injected by the CLI. Hidden, but part of the `parentUuid` chain |
| `ai-title` / `custom-title` | Session title (`aiTitle` / `customTitle`; the user's own title wins) |
| `summary` | Title in older CLI versions |
| `last-prompt` | `lastPrompt`: the last thing the user typed |
| `cost-state` | `totalCostUSD` and per-model usage for the session |
| `permission-mode` | `permissionMode` currently in effect |
| anything else | Ignored (`api-request*`, `data-flow-records`, `file-history-*`, `queue-operation`, `mode`, …) |

Conversation records (`user`, `assistant`, `system`, `attachment`) carry `uuid`, `parentUuid`, `timestamp`
(RFC 3339), `sessionId`, `cwd`, `gitBranch`, `version` and `isSidechain` (`true` = subagent traffic, hidden).

## Which records are shown
Records form a tree through `parentUuid`. The visible conversation is built like this:

1. Start at the **last** conversation record and follow `parentUuid` back to the root. After a compaction the
   boundary record has `parentUuid: null` and `logicalParentUuid` pointing to the pre-compaction history;
   the walk follows it.
   Branches left behind by a rewind are not on this path, so they are not shown.
2. **Parallel tool calls** branch too: each `tool_use` block is its own record, and each result's
   `parentUuid` is its own call's record, so only one of them is on the path. The parser adds back
   every record of an included assistant message (same `message.id`) and every `tool_result` whose
   `tool_use_id` belongs to an included call.

Verified on real sessions: after step 2 no messages are lost. The only calls left without a result are the ones
still running.

## Derived metadata
- **Title:** `custom-title`, else `ai-title`, else `summary`, else the first prompt (cut to 80 characters).
- **First prompt:** the first user text that does not start with `<` (slash commands are stored as
  `<command-name>…`), else the first user text.
- **Message count:** prompts typed by a person + assistant messages.
- **Model:** of the last assistant message (`<synthetic>` placeholders are skipped).
- **Started / last activity:** min / max `timestamp` of the conversation records.
- Tool result text is cut to 64 KiB by default (`truncated: true`).
