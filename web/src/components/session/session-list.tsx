"use client";

import Link from "next/link";
import { useRouter } from "next/navigation";
import { useCallback, useEffect, useState } from "react";
import { MessageSquare, Plus } from "lucide-react";
import { api, errorMessage } from "@/lib/api";
import { SESSION_MODES, type Project, type Workspace, type WorkspaceSession } from "@/lib/types";
import { Field, NativeSelect, useAction } from "@/components/app/form";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Textarea } from "@/components/ui/textarea";

const PAGE = 30;

function ago(unix: number | null): string {
  if (!unix) return "";
  const s = Math.max(0, Date.now() / 1000 - unix);
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  if (s < 30 * 86400) return `${Math.floor(s / 86400)} d ago`;
  return new Date(unix * 1000).toLocaleDateString();
}

/** Sessions of a workspace, newest first, with a button to start one. */
export function SessionList({
  ws,
  projects,
  canOperate,
  isAdmin,
}: {
  ws: Workspace;
  projects: Project[];
  canOperate: boolean;
  isAdmin: boolean;
}) {
  const [sessions, setSessions] = useState<WorkspaceSession[] | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [project, setProject] = useState<string>("");
  const [open, setOpen] = useState(false);

  const load = useCallback(
    (offset = 0) => {
      const q = new URLSearchParams({ limit: String(PAGE), offset: String(offset) });
      if (project) q.set("project_id", project);
      return api<{ sessions: WorkspaceSession[]; has_more: boolean }>(`/workspaces/${ws.slug}/sessions?${q}`).then(
        (r) => {
          setSessions((prev) => (offset === 0 ? r.sessions : [...(prev ?? []), ...r.sessions]));
          setHasMore(r.has_more);
          setError(null);
        },
        (e) => setError(errorMessage(e)),
      );
    },
    [ws.slug, project],
  );
  useEffect(() => {
    void load();
  }, [load]);

  return (
    <Card>
      <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-2">
        <div className="space-y-1">
          <CardTitle>Sessions</CardTitle>
          <CardDescription>Claude Code conversations in this workspace&apos;s projects, from Codeport or anywhere else.</CardDescription>
        </div>
        <div className="flex items-center gap-2">
          {projects.length > 1 && (
            <NativeSelect value={project} onChange={(e) => setProject(e.target.value)} aria-label="Filter by project">
              <option value="">All projects</option>
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </NativeSelect>
          )}
          {canOperate && projects.length > 0 && (
            <Button size="sm" onClick={() => setOpen(true)}>
              <Plus className="size-4" /> New session
            </Button>
          )}
        </div>
      </CardHeader>
      <CardContent>
        {error && <p className="text-sm text-destructive">{error}</p>}
        {sessions === null ? (
          <p className="text-sm text-muted-foreground">Loading…</p>
        ) : sessions.length === 0 ? (
          <p className="text-sm text-muted-foreground">No sessions yet.</p>
        ) : (
          <ul className="divide-y">
            {sessions.map((s) => (
              <li key={s.session_id}>
                <Link href={`/s/${s.session_id}`} className="flex items-start gap-3 py-2.5 hover:bg-muted/40">
                  <MessageSquare className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-sm font-medium">{s.title || s.first_prompt || "Untitled"}</p>
                    <p className="truncate text-xs text-muted-foreground">
                      {[
                        s.project_name,
                        s.started_by ?? (s.origin === "cli" ? "outside Codeport" : null),
                        `${s.message_count} messages`,
                        s.cost_usd != null ? `$${s.cost_usd.toFixed(2)}` : null,
                      ]
                        .filter(Boolean)
                        .join(" · ")}
                    </p>
                  </div>
                  <span className="shrink-0 text-xs text-muted-foreground">{ago(s.last_activity)}</span>
                  {s.origin !== "cli" && (
                    <Badge variant="outline" className="shrink-0">
                      {s.origin}
                    </Badge>
                  )}
                </Link>
              </li>
            ))}
          </ul>
        )}
        {hasMore && (
          <Button variant="ghost" size="sm" className="mt-2" onClick={() => load(sessions?.length ?? 0)}>
            Show more
          </Button>
        )}
      </CardContent>
      <NewSessionDialog ws={ws} projects={projects} isAdmin={isAdmin} open={open} onOpenChange={setOpen} />
    </Card>
  );
}

function NewSessionDialog({
  ws,
  projects,
  isAdmin,
  open,
  onOpenChange,
}: {
  ws: Workspace;
  projects: Project[];
  isAdmin: boolean;
  open: boolean;
  onOpenChange: (o: boolean) => void;
}) {
  const router = useRouter();
  const { busy, run } = useAction();
  const defaultMode = ws.default_permission_mode === "default" ? "manual" : ws.default_permission_mode;
  const [projectId, setProjectId] = useState(String(projects[0]?.id ?? ""));
  const [prompt, setPrompt] = useState("");
  const [mode, setMode] = useState(defaultMode);
  const [model, setModel] = useState("");

  async function start(e: React.FormEvent) {
    e.preventDefault();
    let id = "";
    const ok = await run(async () => {
      const r = await api<{ session_id: string }>("/sessions", "POST", {
        workspace: ws.slug,
        project_id: Number(projectId),
        ...(prompt.trim() ? { prompt: prompt.trim() } : {}),
        permission_mode: mode,
        ...(model.trim() ? { model: model.trim() } : {}),
      });
      id = r.session_id;
    });
    if (ok) router.push(`/s/${id}`);
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>New session</DialogTitle>
          <DialogDescription>Starts Claude Code in the project folder on the server.</DialogDescription>
        </DialogHeader>
        <form className="grid gap-4" onSubmit={start}>
          <div className="grid gap-1.5">
            <Label htmlFor="ns-project">Project</Label>
            <NativeSelect id="ns-project" value={projectId} onChange={(e) => setProjectId(e.target.value)}>
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name} ({p.path})
                </option>
              ))}
            </NativeSelect>
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="ns-prompt">First message</Label>
            <Textarea
              id="ns-prompt"
              rows={4}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder="What should Claude do?"
            />
          </div>
          <div className="grid gap-4 sm:grid-cols-2">
            <div className="grid gap-1.5">
              <Label htmlFor="ns-mode">Permissions</Label>
              <NativeSelect id="ns-mode" value={mode} onChange={(e) => setMode(e.target.value)}>
                {SESSION_MODES.filter((m) => m.value !== "bypassPermissions" || isAdmin).map((m) => (
                  <option key={m.value} value={m.value} title={m.hint}>
                    {m.label}
                  </option>
                ))}
              </NativeSelect>
              <p className="text-xs text-muted-foreground">{SESSION_MODES.find((m) => m.value === mode)?.hint}</p>
            </div>
            <Field
              id="ns-model"
              label="Model"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              placeholder={ws.default_model ?? "default"}
              hint="Optional, e.g. sonnet or opus."
            />
          </div>
          <Button type="submit" disabled={busy || !projectId}>
            Start session
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}
