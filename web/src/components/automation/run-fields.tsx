"use client";

import { SESSION_MODES, type Project, type Workspace } from "@/lib/types";
import { Field, NativeSelect } from "@/components/app/form";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";

/** Project and run options shared by schedules and webhooks. */
export interface RunFieldsValue {
  projectId: string;
  worktree: boolean;
  mode: string;
  model: string;
  budget: string;
}

export function initialRunFields(
  ws: Workspace,
  projects: Project[],
  from?: { project_id: number; use_worktree: boolean; permission_mode: string | null; model: string | null; budget_usd: number | null },
): RunFieldsValue {
  const wsMode = ws.default_permission_mode === "default" ? "manual" : ws.default_permission_mode;
  const mode = from?.permission_mode === "default" ? "manual" : from?.permission_mode;
  return {
    projectId: String(from?.project_id ?? projects[0]?.id ?? ""),
    worktree: from?.use_worktree ?? true,
    mode: mode ?? wsMode,
    model: from?.model ?? "",
    budget: from?.budget_usd != null ? String(from.budget_usd) : "",
  };
}

/** The request fields for these values. */
export function runFieldsBody(v: RunFieldsValue) {
  return {
    project_id: Number(v.projectId),
    worktree: v.worktree,
    permission_mode: v.mode,
    ...(v.model.trim() ? { model: v.model.trim() } : {}),
    ...(v.budget.trim() ? { max_budget_usd: Number(v.budget) } : {}),
  };
}

export function RunFields({
  id,
  ws,
  projects,
  isAdmin,
  value,
  onChange,
}: {
  id: string;
  ws: Workspace;
  projects: Project[];
  isAdmin: boolean;
  value: RunFieldsValue;
  onChange: (v: RunFieldsValue) => void;
}) {
  const set = (patch: Partial<RunFieldsValue>) => onChange({ ...value, ...patch });
  return (
    <>
      <div className="grid gap-1.5">
        <Label htmlFor={`${id}-project`}>Project</Label>
        <NativeSelect id={`${id}-project`} value={value.projectId} onChange={(e) => set({ projectId: e.target.value })}>
          {projects.map((p) => (
            <option key={p.id} value={p.id}>
              {p.name} ({p.path})
            </option>
          ))}
        </NativeSelect>
      </div>
      <div className="flex items-start gap-3">
        <Switch id={`${id}-worktree`} checked={value.worktree} onCheckedChange={(v) => set({ worktree: v })} />
        <div className="grid gap-0.5">
          <Label htmlFor={`${id}-worktree`}>Separate worktree</Label>
          <p className="text-xs text-muted-foreground">
            Each run works on its own branch <code>codeport/task-N</code>, leaving the project folder untouched. Needs a git repository.
          </p>
        </div>
      </div>
      <div className="grid gap-4 sm:grid-cols-3">
        <div className="grid gap-1.5">
          <Label htmlFor={`${id}-mode`}>Permissions</Label>
          <NativeSelect id={`${id}-mode`} value={value.mode} onChange={(e) => set({ mode: e.target.value })}>
            {SESSION_MODES.filter((m) => m.value !== "bypassPermissions" || isAdmin).map((m) => (
              <option key={m.value} value={m.value}>
                {m.label}
              </option>
            ))}
          </NativeSelect>
        </div>
        <Field id={`${id}-model`} label="Model" value={value.model} onChange={(e) => set({ model: e.target.value })} placeholder={ws.default_model ?? "default"} />
        <Field
          id={`${id}-budget`}
          label="Budget (USD)"
          type="number"
          min="0.01"
          step="0.01"
          value={value.budget}
          onChange={(e) => set({ budget: e.target.value })}
          placeholder={ws.budget_usd_per_task != null ? String(ws.budget_usd_per_task) : "none"}
        />
      </div>
      <p className="text-xs text-muted-foreground">
        {SESSION_MODES.find((m) => m.value === value.mode)?.hint}. Nobody watches these runs: permission prompts wait until someone answers
        them (you get a notification).
      </p>
    </>
  );
}
