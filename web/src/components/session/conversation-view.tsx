"use client";

import { Brain, LoaderCircle, TerminalSquare } from "lucide-react";
import type { Block, Entry } from "@/lib/types";
import { cn } from "@/lib/utils";
import type { Draft, PendingPrompt } from "./conversation";
import { Markdown } from "./markdown";
import { ToolCard } from "./tool-card";

type ToolResult = Extract<Block, { type: "tool_result" }>;

/** `<command-name>/x</command-name>` and friends: what the CLI stores for slash commands. */
function commandText(text: string): string | null {
  const name = /<command-name>([\s\S]*?)<\/command-name>/.exec(text)?.[1];
  if (name) {
    const args = /<command-args>([\s\S]*?)<\/command-args>/.exec(text)?.[1]?.trim();
    return args ? `${name} ${args}` : name;
  }
  const out = /<local-command-stdout>([\s\S]*?)<\/local-command-stdout>/.exec(text)?.[1];
  return out !== undefined ? out.trim() || "(no output)" : null;
}

function UserBubble({ text, by, pending }: { text: string; by?: string; pending?: boolean }) {
  const command = commandText(text);
  return (
    <div className="flex flex-col items-end gap-1">
      {by && <span className="text-xs text-muted-foreground">{by}</span>}
      <div
        className={cn(
          "max-w-[85%] rounded-2xl rounded-tr-sm bg-primary px-3.5 py-2 text-sm whitespace-pre-wrap text-primary-foreground",
          pending && "opacity-60",
          command !== null && "bg-muted font-mono text-xs text-foreground",
        )}
      >
        {command !== null ? (
          <span className="inline-flex items-center gap-1.5">
            <TerminalSquare className="size-3.5" />
            {command}
          </span>
        ) : (
          text
        )}
      </div>
    </div>
  );
}

function Thinking({ text }: { text: string }) {
  return (
    <details className="text-xs text-muted-foreground">
      <summary className="inline-flex cursor-pointer items-center gap-1.5 select-none">
        <Brain className="size-3.5" /> Thinking
      </summary>
      <p className="mt-1 border-l-2 pl-3 whitespace-pre-wrap">{text}</p>
    </details>
  );
}

export function ConversationView({
  entries,
  sentBy,
  pending,
  draft,
  busy,
  userName,
}: {
  entries: Entry[];
  sentBy: Record<string, string>;
  pending: PendingPrompt[];
  draft: Draft | null;
  busy: boolean;
  userName: (id: number) => string | undefined;
}) {
  const results = new Map<string, ToolResult>();
  for (const e of entries) {
    if (e.role !== "user") continue;
    for (const b of e.blocks) if (b.type === "tool_result") results.set(b.tool_use_id, b);
  }
  return (
    <div className="space-y-4">
      {entries.map((e) => {
        if (e.role === "user") {
          const text = e.blocks.filter((b) => b.type === "text").map((b) => (b as { text: string }).text).join("\n\n");
          if (!text) return null; // tool results are shown with their calls
          if (/^\[Request interrupted by user[^\]]*\]$/.test(text.trim())) {
            return (
              <p key={e.uuid} className="text-center text-xs text-muted-foreground">
                Interrupted
              </p>
            );
          }
          return <UserBubble key={e.uuid} text={text} by={sentBy[e.uuid]} />;
        }
        if (e.role === "system") {
          if (e.subtype === "turn_duration" || (!e.content && !e.subtype)) return null;
          return (
            <p
              key={e.uuid}
              className={cn("text-center text-xs text-muted-foreground", e.level === "error" && "text-destructive")}
            >
              {e.content || e.subtype}
            </p>
          );
        }
        return (
          <div key={e.uuid} className="space-y-2">
            {e.blocks.map((b, i) => {
              switch (b.type) {
                case "text":
                  return <Markdown key={i} text={b.text} />;
                case "thinking":
                  return <Thinking key={i} text={b.thinking} />;
                case "tool_use":
                  return <ToolCard key={i} call={b} result={results.get(b.id)} running={busy} />;
                default:
                  return null;
              }
            })}
          </div>
        );
      })}
      {pending.map((p) => (
        <UserBubble key={`p${p.seq}`} text={p.text} by={userName(p.userId)} pending />
      ))}
      {draft && (draft.text || draft.thinking) && (
        <div className="space-y-2">
          {draft.thinking && <Thinking text={draft.thinking} />}
          {draft.text && <p className="text-sm whitespace-pre-wrap">{draft.text}</p>}
        </div>
      )}
      {busy && (
        <p className="flex items-center gap-2 text-xs text-muted-foreground">
          <LoaderCircle className="size-3.5 animate-spin" /> Claude is working…
        </p>
      )}
    </div>
  );
}
