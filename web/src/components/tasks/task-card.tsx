"use client";

import Link from "next/link";
import { GitBranch, MessageSquare, ShieldQuestion } from "lucide-react";
import { api, usd } from "@/lib/api";
import type { Task } from "@/lib/types";
import { useAction } from "@/components/app/form";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const statusStyle: Record<Task["status"], string> = {
  queued: "",
  running: "border-sky-500/50 text-sky-700 dark:text-sky-400",
  succeeded: "border-emerald-500/50 text-emerald-700 dark:text-emerald-400",
  failed: "border-red-500/50 text-red-700 dark:text-red-400",
  cancelled: "text-muted-foreground",
};

export function duration(ms: number | null): string | null {
  if (ms == null) return null;
  const s = Math.round(ms / 1000);
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  return m < 60 ? `${m}m ${s % 60}s` : `${Math.floor(m / 60)}h ${m % 60}m`;
}

export function TaskCard({ task: t, slug, onChange }: { task: Task; slug: string; onChange: () => void }) {
  const { busy, run } = useAction();
  const meta = [
    t.schedule_name ? `Scheduled: ${t.schedule_name}` : t.webhook_name ? `Webhook: ${t.webhook_name}` : null,
    t.project_name,
    t.created_by_name,
    t.model,
    t.cost_usd != null ? usd(t.cost_usd) : null,
    duration(t.duration_ms),
  ].filter(Boolean);
  return (
    <div className={cn("space-y-2 rounded-lg border bg-card p-3 text-sm", t.needs_input && "border-amber-500/60")}>
      <div className="flex items-start gap-2">
        <p className="min-w-0 flex-1 font-medium break-words">{t.title}</p>
        <Badge variant="outline" className={statusStyle[t.status]}>
          {t.status}
        </Badge>
      </div>
      <p className="text-xs text-muted-foreground">
        #{t.id} · {meta.join(" · ")}
      </p>
      {t.needs_input && (
        <p className="flex items-center gap-1.5 text-xs font-medium text-amber-700 dark:text-amber-400">
          <ShieldQuestion className="size-3.5" /> Waiting for a permission answer
        </p>
      )}
      {t.error && <p className="text-xs text-destructive">{t.error}</p>}
      {t.result && t.status === "succeeded" && (
        <details className="text-xs">
          <summary className="cursor-pointer text-muted-foreground">Result</summary>
          <p className="mt-1 whitespace-pre-wrap">{t.result}</p>
        </details>
      )}
      {t.branch && (
        <p className="flex items-center gap-1 font-mono text-xs text-muted-foreground">
          <GitBranch className="size-3" /> {t.branch}
          {!t.worktree && t.status !== "queued" && <span className="font-sans">(worktree removed)</span>}
        </p>
      )}
      <div className="flex flex-wrap gap-1">
        {t.session_id && (
          <Button size="sm" variant={t.needs_input ? "default" : "outline"} render={<Link href={`/s/${t.session_id}`} />}>
            <MessageSquare className="size-3.5" /> {t.needs_input ? "Answer" : "Session"}
          </Button>
        )}
        {t.worktree && (
          <Button size="sm" variant="outline" render={<Link href={`/w/${slug}/p/${t.project_id}?tab=changes&task=${t.id}`} />}>
            Changes
          </Button>
        )}
        {t.can_manage && (t.status === "queued" || t.status === "running") && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => run(() => api(`/tasks/${t.id}/cancel`, "POST"), "Task cancelled").then(onChange)}
          >
            Cancel
          </Button>
        )}
        {t.can_manage && t.worktree && !["queued", "running"].includes(t.status) && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            title={`Deletes the folder and uncommitted changes in it. The branch ${t.branch} is kept.`}
            onClick={() => {
              if (confirm(`Remove the worktree of task #${t.id}? Uncommitted changes in it are lost; the branch ${t.branch} stays.`)) {
                void run(() => api(`/tasks/${t.id}/worktree`, "DELETE"), "Worktree removed").then(onChange);
              }
            }}
          >
            Remove worktree
          </Button>
        )}
      </div>
    </div>
  );
}
