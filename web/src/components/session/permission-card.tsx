"use client";

import { useState } from "react";
import { ShieldQuestion } from "lucide-react";
import { api } from "@/lib/api";
import type { PermissionRequest } from "@/lib/types";
import { useAction } from "@/components/app/form";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { toolSummary } from "./conversation";

/** A pending permission prompt with Allow / Deny. */
export function PermissionCard({
  sessionId,
  req,
  canAnswer,
}: {
  sessionId: string;
  req: PermissionRequest;
  canAnswer: boolean;
}) {
  const { busy, run } = useAction();
  const [reason, setReason] = useState("");
  const answer = (behavior: "allow" | "deny") =>
    run(() =>
      api(`/sessions/${sessionId}/permissions/${encodeURIComponent(req.request_id)}`, "POST", {
        behavior,
        ...(behavior === "deny" && reason.trim() ? { message: reason.trim() } : {}),
      }),
    );
  const summary = toolSummary(req.tool_name, req.input);
  return (
    <div className="space-y-2 rounded-lg border border-amber-500/50 bg-amber-500/5 p-3 text-sm">
      <div className="flex items-center gap-2 font-medium">
        <ShieldQuestion className="size-4 text-amber-600" />
        Claude wants to use {req.display_name || req.tool_name}
      </div>
      {summary && <pre className="overflow-x-auto rounded bg-muted p-2 font-mono text-xs whitespace-pre-wrap">{summary}</pre>}
      {req.description && <p className="text-muted-foreground">{req.description}</p>}
      {req.decision_reason && <p className="text-xs text-muted-foreground">{req.decision_reason}</p>}
      <details className="text-xs">
        <summary className="cursor-pointer text-muted-foreground">Full input</summary>
        <pre className="mt-1 max-h-64 overflow-auto rounded bg-muted p-2 font-mono whitespace-pre-wrap">
          {JSON.stringify(req.input, null, 2)}
        </pre>
      </details>
      {canAnswer ? (
        <div className="flex flex-wrap items-center gap-2">
          <Button size="sm" disabled={busy} onClick={() => answer("allow")}>
            Allow
          </Button>
          <Button size="sm" variant="outline" disabled={busy} onClick={() => answer("deny")}>
            Deny
          </Button>
          <Input
            className="h-8 max-w-xs flex-1"
            placeholder="Reason for Claude (optional)"
            value={reason}
            onChange={(e) => setReason(e.target.value)}
          />
        </div>
      ) : (
        <p className="text-xs text-muted-foreground">Waiting for an editor to answer.</p>
      )}
    </div>
  );
}
