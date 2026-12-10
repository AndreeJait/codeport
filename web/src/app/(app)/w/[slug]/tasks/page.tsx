"use client";

import { useParams } from "next/navigation";
import { useCallback, useEffect, useState } from "react";
import { Bell, Plus } from "lucide-react";
import { api, errorMessage } from "@/lib/api";
import { can, type Task } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { useWorkspace } from "@/components/app/use-workspace";
import { PageHeader } from "@/components/app/form";
import { WorkspaceNav } from "@/components/app/workspace-nav";
import { useNotifications } from "@/components/tasks/notifications";
import { NewTaskDialog } from "@/components/tasks/new-task-dialog";
import { TaskCard } from "@/components/tasks/task-card";
import { Button } from "@/components/ui/button";

const COLUMNS = [
  { title: "Queued", match: (t: Task) => t.status === "queued" },
  { title: "Running", match: (t: Task) => t.status === "running" },
  { title: "Done", match: (t: Task) => !["queued", "running"].includes(t.status) },
];

export default function TasksPage() {
  const { slug } = useParams<{ slug: string }>();
  const { me } = useSession();
  const { ws, projects, error: wsError } = useWorkspace(slug);
  const [tasks, setTasks] = useState<Task[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState(false);
  const notifications = useNotifications();

  const load = useCallback(
    () =>
      api<{ tasks: Task[] }>(`/workspaces/${slug}/tasks?limit=100`).then(
        (r) => {
          setTasks(r.tasks);
          setError(null);
        },
        (e) => setError(errorMessage(e)),
      ),
    [slug],
  );
  useEffect(() => {
    void load();
  }, [load]);
  // Follow progress while something is queued or running.
  const active = tasks?.some((t) => t.status === "queued" || t.status === "running");
  useEffect(() => {
    if (!active) return;
    const id = setInterval(() => {
      if (document.visibilityState === "visible") void load();
    }, 4000);
    return () => clearInterval(id);
  }, [active, load]);

  if (wsError) return <p className="text-sm text-destructive">{wsError}</p>;
  if (!ws) return <p className="text-sm text-muted-foreground">Loading…</p>;
  const canOperate = can(ws.role, me.is_admin, "operate");

  return (
    <>
      <PageHeader title={`${ws.name} · Tasks`} description="Prompts Claude works on in the background.">
        {notifications.permission === "default" && (
          <Button variant="outline" onClick={notifications.enable}>
            <Bell className="size-4" /> Notify me
          </Button>
        )}
        {canOperate && projects.length > 0 && (
          <Button onClick={() => setOpen(true)}>
            <Plus className="size-4" /> New task
          </Button>
        )}
      </PageHeader>
      <WorkspaceNav slug={slug} canManage={can(ws.role, me.is_admin, "manage")} />
      {error && <p className="text-sm text-destructive">{error}</p>}
      {tasks === null ? (
        <p className="text-sm text-muted-foreground">Loading…</p>
      ) : (
        <div className="grid gap-4 md:grid-cols-3">
          {COLUMNS.map((c) => {
            const list = tasks.filter(c.match);
            return (
              <section key={c.title} className="space-y-2">
                <h2 className="text-sm font-medium text-muted-foreground">
                  {c.title} <span className="text-xs">({list.length})</span>
                </h2>
                {list.length === 0 ? (
                  <p className="rounded-lg border border-dashed p-4 text-center text-xs text-muted-foreground">Nothing here.</p>
                ) : (
                  list.map((t) => <TaskCard key={t.id} task={t} slug={slug} onChange={() => void load()} />)
                )}
              </section>
            );
          })}
        </div>
      )}
      {canOperate && projects.length > 0 && (
        <NewTaskDialog
          ws={ws}
          projects={projects}
          isAdmin={me.is_admin}
          open={open}
          onOpenChange={setOpen}
          onCreated={() => void load()}
        />
      )}
    </>
  );
}
