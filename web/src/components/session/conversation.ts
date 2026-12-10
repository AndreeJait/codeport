/**
 * Conversation state for the session view: the transcript history (from
 * /messages) merged with live CLI output (from the SSE stream).
 *
 * Live `assistant`/`user` messages carry the same uuids as the transcript, so
 * merging is a dedupe by uuid. Streamed text (`stream_event` deltas) is shown
 * as a draft until the finished message arrives.
 */
import type { Block, Entry, LiveEvent } from "@/lib/types";

export interface PendingPrompt {
  seq: number;
  userId: number;
  text: string;
}

export interface Draft {
  messageId: string | null;
  text: string;
  thinking: string;
}

export interface Conversation {
  entries: Entry[];
  /** Index of entries[0] in the full transcript (for "load earlier"). */
  start: number;
  sentBy: Record<string, string>;
  pending: PendingPrompt[];
  draft: Draft | null;
}

export const empty: Conversation = { entries: [], start: 0, sentBy: {}, pending: [], draft: null };

export type Action =
  | { type: "history"; entries: Entry[]; start: number; sentBy: Record<string, string> }
  | { type: "earlier"; entries: Entry[]; start: number; sentBy: Record<string, string> }
  | { type: "live"; event: LiveEvent };

type Json = Record<string, unknown>;
const obj = (v: unknown): Json => (v && typeof v === "object" ? (v as Json) : {});
const str = (v: unknown): string | null => (typeof v === "string" ? v : null);

/** CLI message content → blocks (mirrors the daemon's transcript parser). */
export function toBlocks(content: unknown): Block[] {
  if (typeof content === "string") return content.trim() ? [{ type: "text", text: content }] : [];
  if (!Array.isArray(content)) return [];
  const out: Block[] = [];
  for (const raw of content) {
    const b = obj(raw);
    switch (b.type) {
      case "text":
        if (str(b.text) !== null) out.push({ type: "text", text: b.text as string });
        break;
      case "thinking":
        if (str(b.thinking)?.trim()) out.push({ type: "thinking", thinking: b.thinking as string });
        break;
      case "redacted_thinking":
        break;
      case "tool_use":
      case "server_tool_use":
        out.push({ type: "tool_use", id: str(b.id) ?? "", name: str(b.name) ?? "", input: b.input ?? null });
        break;
      case "tool_result": {
        let text = "";
        let images = 0;
        if (typeof b.content === "string") text = b.content;
        else if (Array.isArray(b.content)) {
          for (const p of b.content.map(obj)) {
            if (p.type === "text") text += (text ? "\n" : "") + (str(p.text) ?? "");
            else if (p.type === "image") images++;
          }
        }
        out.push({
          type: "tool_result",
          tool_use_id: str(b.tool_use_id) ?? "",
          content: text,
          is_error: b.is_error === true,
          images,
          truncated: false,
        });
        break;
      }
      case "image":
        out.push({ type: "image", media_type: str(obj(b.source).media_type) });
        break;
      default:
        out.push({ type: "other", kind: String(b.type) });
    }
  }
  return out;
}

function hasUuid(entries: Entry[], uuid: string | null): boolean {
  return uuid !== null && entries.some((e) => e.uuid === uuid);
}

/** Add an assistant message, merging blocks of the same API message. */
function addAssistant(entries: Entry[], uuid: string, messageId: string | null, model: string | null, blocks: Block[]): Entry[] {
  if (blocks.length === 0) return entries;
  const last = entries[entries.length - 1];
  if (last?.role === "assistant" && messageId !== null && last.message_id === messageId) {
    return [...entries.slice(0, -1), { ...last, blocks: [...last.blocks, ...blocks] }];
  }
  return [...entries, { uuid, timestamp: new Date().toISOString(), role: "assistant", message_id: messageId, model, blocks }];
}

function applyClaude(c: Conversation, data: Json): Conversation {
  const uuid = str(data.uuid);
  switch (data.type) {
    case "stream_event": {
      const ev = obj(data.event);
      if (str(data.parent_tool_use_id)) return c; // subagent traffic
      if (ev.type === "message_start") {
        return { ...c, draft: { messageId: str(obj(ev.message).id), text: "", thinking: "" } };
      }
      if (ev.type === "content_block_delta") {
        const d = obj(ev.delta);
        const draft = c.draft ?? { messageId: null, text: "", thinking: "" };
        if (d.type === "text_delta") return { ...c, draft: { ...draft, text: draft.text + (str(d.text) ?? "") } };
        if (d.type === "thinking_delta") return { ...c, draft: { ...draft, thinking: draft.thinking + (str(d.thinking) ?? "") } };
      }
      return c;
    }
    case "assistant": {
      if (str(data.parent_tool_use_id) || hasUuid(c.entries, uuid)) return c;
      const msg = obj(data.message);
      const model = str(msg.model);
      const entries = addAssistant(
        c.entries,
        uuid ?? `live-${Math.random()}`,
        str(msg.id),
        model && !model.startsWith("<") ? model : null,
        toBlocks(msg.content),
      );
      // The finished block replaces its streamed draft.
      return { ...c, entries, draft: c.draft ? { ...c.draft, text: "", thinking: "" } : null };
    }
    case "user": {
      if (str(data.parent_tool_use_id)) return c;
      const blocks = toBlocks(obj(data.message).content);
      let pending = c.pending;
      if (data.isReplay === true) {
        const text = blocks.find((b) => b.type === "text");
        const i = pending.findIndex((p) => text?.type === "text" && p.text === text.text);
        if (i >= 0) pending = [...pending.slice(0, i), ...pending.slice(i + 1)];
      }
      if (hasUuid(c.entries, uuid) || blocks.length === 0) return { ...c, pending };
      return {
        ...c,
        pending,
        entries: [...c.entries, { uuid: uuid ?? `live-${Math.random()}`, timestamp: new Date().toISOString(), role: "user", blocks }],
      };
    }
    case "result": {
      const failed = data.is_error === true && data.subtype !== "error_during_execution";
      const entries: Entry[] = failed
        ? [
            ...c.entries,
            {
              uuid: uuid ?? `result-${Math.random()}`,
              timestamp: new Date().toISOString(),
              role: "system",
              subtype: "error",
              level: "error",
              content: str(data.result) ?? `The turn failed (${String(data.subtype)}).`,
            },
          ]
        : c.entries;
      return { ...c, entries, draft: null, pending: [] };
    }
    default:
      return c;
  }
}

export function reduce(c: Conversation, a: Action): Conversation {
  switch (a.type) {
    case "history":
      // The transcript is written as the session runs: it replaces what we had.
      return { ...c, entries: a.entries, start: a.start, sentBy: { ...c.sentBy, ...a.sentBy } };
    case "earlier": {
      const known = new Set(c.entries.map((e) => e.uuid));
      return {
        ...c,
        entries: [...a.entries.filter((e) => !known.has(e.uuid)), ...c.entries],
        start: a.start,
        sentBy: { ...c.sentBy, ...a.sentBy },
      };
    }
    case "live": {
      const e = a.event;
      if (e.kind === "prompt") {
        if (c.pending.some((p) => p.seq === e.seq)) return c;
        return { ...c, pending: [...c.pending, { seq: e.seq, userId: e.user_id, text: e.text }] };
      }
      if (e.kind === "claude") return applyClaude(c, e.data);
      if (e.kind === "state" && !e.state.alive) return { ...c, draft: null, pending: [] };
      return c;
    }
  }
}

/** One-line summary of a tool call's input. */
export function toolSummary(name: string, input: unknown): string {
  const i = obj(input);
  const pick = (...keys: string[]) => keys.map((k) => str(i[k])).find((v) => v) ?? "";
  switch (name) {
    case "Bash":
      return pick("command");
    case "Read":
    case "Write":
    case "Edit":
    case "MultiEdit":
    case "NotebookEdit":
      return pick("file_path", "notebook_path");
    case "Grep":
    case "Glob":
      return [pick("pattern"), pick("path")].filter(Boolean).join("  in ");
    case "WebFetch":
      return pick("url");
    case "WebSearch":
      return pick("query");
    case "Task":
    case "Agent":
      return pick("description", "prompt");
    case "TodoWrite":
      return "update the todo list";
    default:
      return pick("description", "command", "file_path", "path", "url", "query", "pattern");
  }
}
