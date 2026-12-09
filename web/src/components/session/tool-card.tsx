"use client";

import { CircleAlert, LoaderCircle, Wrench } from "lucide-react";
import type { Block } from "@/lib/types";
import { toolSummary } from "./conversation";

type ToolUse = Extract<Block, { type: "tool_use" }>;
type ToolResult = Extract<Block, { type: "tool_result" }>;

/** A tool call with its result, collapsed to one line. */
export function ToolCard({ call, result, running }: { call: ToolUse; result?: ToolResult; running: boolean }) {
  const summary = toolSummary(call.name, call.input);
  const input = JSON.stringify(call.input, null, 2);
  return (
    <details className="group rounded-lg border bg-card text-sm">
      <summary className="flex cursor-pointer list-none items-center gap-2 px-3 py-1.5 select-none">
        {result?.is_error ? (
          <CircleAlert className="size-3.5 shrink-0 text-destructive" />
        ) : !result && running ? (
          <LoaderCircle className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
        ) : (
          <Wrench className="size-3.5 shrink-0 text-muted-foreground" />
        )}
        <span className="font-medium">{call.name}</span>
        <span className="truncate font-mono text-xs text-muted-foreground">{summary}</span>
      </summary>
      <div className="space-y-2 border-t px-3 py-2">
        {input !== "{}" && input !== "null" && (
          <pre className="max-h-64 overflow-auto rounded bg-muted p-2 font-mono text-xs whitespace-pre-wrap">{input}</pre>
        )}
        {result ? (
          <>
            <pre
              className={`max-h-80 overflow-auto rounded p-2 font-mono text-xs whitespace-pre-wrap ${
                result.is_error ? "bg-destructive/10 text-destructive" : "bg-muted"
              }`}
            >
              {result.content || (result.images ? "" : "(no output)")}
            </pre>
            {result.images > 0 && <p className="text-xs text-muted-foreground">{result.images} image(s) returned.</p>}
            {result.truncated && <p className="text-xs text-muted-foreground">Output cut; see the transcript for all of it.</p>}
          </>
        ) : (
          <p className="text-xs text-muted-foreground">{running ? "Running…" : "No result recorded."}</p>
        )}
      </div>
    </details>
  );
}
