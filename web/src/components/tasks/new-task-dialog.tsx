"use client";

import { useState } from "react";
import { api } from "@/lib/api";
import { SESSION_MODES, type Project, type Workspace } from "@/lib/types";
import { Field, NativeSelect, useAction } from "@/components/app/form";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";

export function NewTaskDialog({
  ws,
  projects,
  isAdmin,
  open,
  onOpenChange,
  onCreated,
}: {
  ws: Workspace;
  projects: Project[];
  isAdmin: boolean;
  open: boolean;
  onOpenChange: (o: boolean) => void;
  onCreated: () => void;
}) {
  const { busy, run } = useAction();
  const defaultMode = ws.default_permission_mode === "default" ? "manual" : ws.default_permission_mode;
  const [projectId, setProjectId] = useState(String(projects[0]?.id ?? ""));
  const [title, setTitle] = useState("");
  const [prompt, setPrompt] = useState("");
  const [worktree, setWorktree] = useState(true);
  const [mode, setMode] = useState(defaultMode);
  const [model, setModel] = useState("");
  const [budget, setBudget] = useState("");

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const ok = await run(
      () =>
        api("/workspaces/" + ws.slug + "/tasks", "POST", {
          project_id: Number(projectId),
          prompt: prompt.trim(),
          ...(title.trim() ? { title: title.trim() } : {}),
          worktree,
          permission_mode: mode,
          ...(model.trim() ? { model: model.trim() } : {}),
          ...(budget.trim() ? { max_budget_usd: Number(budget) } : {}),
        }),
      "Task queued",
    );
    if (ok) {
      setPrompt("");
      setTitle("");
      onOpenChange(false);
      onCreated();
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>New task</DialogTitle>
          <DialogDescription>
            Claude works on it in the background. You get a notification when it finishes, and can answer permission prompts from
            any device.
          </DialogDescription>
        </DialogHeader>
        <form className="grid gap-4" onSubmit={submit}>
          <div className="grid gap-1.5">
            <Label htmlFor="nt-project">Project</Label>
            <NativeSelect id="nt-project" value={projectId} onChange={(e) => setProjectId(e.target.value)}>
              {projects.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name} ({p.path})
                </option>
              ))}
            </NativeSelect>
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="nt-prompt">What should Claude do?</Label>
            <Textarea id="nt-prompt" rows={5} required value={prompt} onChange={(e) => setPrompt(e.target.value)} />
          </div>
          <Field id="nt-title" label="Title" value={title} onChange={(e) => setTitle(e.target.value)} placeholder="From the first line" />
          <div className="flex items-start gap-3">
            <Switch id="nt-worktree" checked={worktree} onCheckedChange={setWorktree} />
            <div className="grid gap-0.5">
              <Label htmlFor="nt-worktree">Separate worktree</Label>
              <p className="text-xs text-muted-foreground">
                Work on a new branch <code>codeport/task-N</code> in its own folder, so the project folder stays untouched. Needs a git
                repository.
              </p>
            </div>
          </div>
          <div className="grid gap-4 sm:grid-cols-3">
            <div className="grid gap-1.5">
              <Label htmlFor="nt-mode">Permissions</Label>
              <NativeSelect id="nt-mode" value={mode} onChange={(e) => setMode(e.target.value)}>
                {SESSION_MODES.filter((m) => m.value !== "bypassPermissions" || isAdmin).map((m) => (
                  <option key={m.value} value={m.value}>
                    {m.label}
                  </option>
                ))}
              </NativeSelect>
            </div>
            <Field id="nt-model" label="Model" value={model} onChange={(e) => setModel(e.target.value)} placeholder={ws.default_model ?? "default"} />
            <Field
              id="nt-budget"
              label="Budget (USD)"
              type="number"
              min="0.01"
              step="0.01"
              value={budget}
              onChange={(e) => setBudget(e.target.value)}
              placeholder={ws.budget_usd_per_task != null ? String(ws.budget_usd_per_task) : "none"}
            />
          </div>
          <p className="text-xs text-muted-foreground">{SESSION_MODES.find((m) => m.value === mode)?.hint}</p>
          <Button type="submit" disabled={busy || !prompt.trim() || !projectId}>
            Queue task
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}
