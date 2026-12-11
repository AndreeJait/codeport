"use client";

import { useParams } from "next/navigation";
import { useCallback, useEffect, useState } from "react";
import { Play, Plus } from "lucide-react";
import { toast } from "sonner";
import { api, errorMessage, formatTime } from "@/lib/api";
import { can, type Schedule, type Webhook } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { useWorkspace } from "@/components/app/use-workspace";
import { PageHeader } from "@/components/app/form";
import { WorkspaceNav } from "@/components/app/workspace-nav";
import { ScheduleDialog } from "@/components/automation/schedule-dialog";
import { WebhookDialog, WebhookTokenDialog } from "@/components/automation/webhook-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";

type Editing<T> = { item?: T; key: number } | null;

export default function AutomationPage() {
  const { slug } = useParams<{ slug: string }>();
  const { me } = useSession();
  const { ws, projects, error: wsError } = useWorkspace(slug);
  const [schedules, setSchedules] = useState<Schedule[] | null>(null);
  const [webhooks, setWebhooks] = useState<Webhook[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editSchedule, setEditSchedule] = useState<Editing<Schedule>>(null);
  const [editWebhook, setEditWebhook] = useState<Editing<Webhook>>(null);
  const [token, setToken] = useState<Webhook | null>(null);

  const load = useCallback(
    () =>
      Promise.all([api<Schedule[]>(`/workspaces/${slug}/schedules`), api<Webhook[]>(`/workspaces/${slug}/webhooks`)]).then(
        ([s, w]) => {
          setSchedules(s);
          setWebhooks(w);
          setError(null);
        },
        (e) => setError(errorMessage(e)),
      ),
    [slug],
  );
  useEffect(() => {
    void load();
  }, [load]);

  async function act(fn: () => Promise<unknown>, done: string) {
    try {
      await fn();
      toast.success(done);
    } catch (e) {
      toast.error(errorMessage(e));
    }
    void load();
  }

  if (wsError) return <p className="text-sm text-destructive">{wsError}</p>;
  if (!ws) return <p className="text-sm text-muted-foreground">Loading…</p>;
  const canOperate = can(ws.role, me.is_admin, "operate") && projects.length > 0;

  return (
    <>
      <PageHeader title={`${ws.name} · Automation`} description="Tasks that start on a timetable or from another tool." />
      <WorkspaceNav slug={slug} canManage={can(ws.role, me.is_admin, "manage")} />
      {error && <p className="text-sm text-destructive">{error}</p>}

      <section className="space-y-3">
        <div className="flex items-center justify-between gap-2">
          <h2 className="font-medium">Schedules</h2>
          {canOperate && (
            <Button size="sm" onClick={() => setEditSchedule({ key: Date.now() })}>
              <Plus className="size-4" /> New schedule
            </Button>
          )}
        </div>
        {schedules === null ? (
          <p className="text-sm text-muted-foreground">Loading…</p>
        ) : schedules.length === 0 ? (
          <p className="rounded-lg border border-dashed p-4 text-center text-xs text-muted-foreground">No schedules yet.</p>
        ) : (
          schedules.map((s) => (
            <div key={s.id} className="space-y-2 rounded-lg border p-3 text-sm">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{s.name}</span>
                {!s.enabled && <Badge variant="secondary">Paused</Badge>}
                <span className="text-xs text-muted-foreground">
                  {s.project_name} · {s.created_by_name}
                </span>
              </div>
              <p className="text-xs text-muted-foreground">
                {s.description} ({s.timezone}) · next {s.enabled ? formatTime(s.next_run_at) : "—"} · last {formatTime(s.last_run_at)}
              </p>
              {s.last_error && <p className="text-xs text-destructive">Last run: {s.last_error}</p>}
              <p className="line-clamp-2 text-xs whitespace-pre-wrap">{s.prompt}</p>
              <div className="flex flex-wrap gap-2">
                {canOperate && (
                  <Button size="sm" variant="outline" onClick={() => act(() => api(`/schedules/${s.id}/run`, "POST"), "Queued")}>
                    <Play className="size-3.5" /> Run now
                  </Button>
                )}
                {s.can_manage && (
                  <>
                    <Button size="sm" variant="outline" onClick={() => setEditSchedule({ item: s, key: Date.now() })}>
                      Edit
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => confirm(`Delete schedule "${s.name}"?`) && act(() => api(`/schedules/${s.id}`, "DELETE"), "Deleted")}
                    >
                      Delete
                    </Button>
                  </>
                )}
              </div>
            </div>
          ))
        )}
      </section>

      <section className="space-y-3">
        <div className="flex items-center justify-between gap-2">
          <h2 className="font-medium">Webhooks</h2>
          {canOperate && (
            <Button size="sm" onClick={() => setEditWebhook({ key: Date.now() })}>
              <Plus className="size-4" /> New webhook
            </Button>
          )}
        </div>
        {webhooks === null ? (
          <p className="text-sm text-muted-foreground">Loading…</p>
        ) : webhooks.length === 0 ? (
          <p className="rounded-lg border border-dashed p-4 text-center text-xs text-muted-foreground">No webhooks yet.</p>
        ) : (
          webhooks.map((w) => (
            <div key={w.id} className="space-y-2 rounded-lg border p-3 text-sm">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{w.name}</span>
                {!w.enabled && <Badge variant="secondary">Disabled</Badge>}
                <span className="text-xs text-muted-foreground">
                  {w.project_name} · {w.created_by_name}
                </span>
              </div>
              <p className="text-xs break-all text-muted-foreground">
                <code>POST {w.path}</code> · last used {formatTime(w.last_used_at)} · up to {w.max_queued} at once
              </p>
              {w.prompt && <p className="line-clamp-2 text-xs whitespace-pre-wrap">{w.prompt}</p>}
              {w.can_manage && (
                <div className="flex flex-wrap gap-2">
                  <Button size="sm" variant="outline" onClick={() => setEditWebhook({ item: w, key: Date.now() })}>
                    Edit
                  </Button>
                  <Button
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      confirm(`Rotate the token of "${w.name}"? The old token stops working.`) &&
                      api<Webhook>(`/webhooks/${w.id}/rotate`, "POST").then(setToken, (e) => toast.error(errorMessage(e)))
                    }
                  >
                    Rotate token
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => confirm(`Delete webhook "${w.name}"?`) && act(() => api(`/webhooks/${w.id}`, "DELETE"), "Deleted")}
                  >
                    Delete
                  </Button>
                </div>
              )}
            </div>
          ))
        )}
      </section>

      {editSchedule && (
        <ScheduleDialog
          key={editSchedule.key}
          ws={ws}
          projects={projects}
          isAdmin={me.is_admin}
          schedule={editSchedule.item}
          open
          onOpenChange={(o) => !o && setEditSchedule(null)}
          onSaved={() => void load()}
        />
      )}
      {editWebhook && (
        <WebhookDialog
          key={editWebhook.key}
          ws={ws}
          projects={projects}
          isAdmin={me.is_admin}
          webhook={editWebhook.item}
          open
          onOpenChange={(o) => !o && setEditWebhook(null)}
          onSaved={() => void load()}
          onToken={setToken}
        />
      )}
      <WebhookTokenDialog webhook={token} onClose={() => setToken(null)} />
    </>
  );
}
