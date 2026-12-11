"use client";

import { useEffect, useMemo, useState } from "react";
import { api, errorMessage } from "@/lib/api";
import type { Project, Schedule, Workspace } from "@/lib/types";
import { Field, NativeSelect, useAction } from "@/components/app/form";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { RunFields, initialRunFields, runFieldsBody } from "./run-fields";

const PRESETS = [
  { label: "Every weekday at 09:00", cron: "0 9 * * 1-5" },
  { label: "Every day at 09:00", cron: "0 9 * * *" },
  { label: "Every day at 02:00", cron: "0 2 * * *" },
  { label: "Every Monday at 08:00", cron: "0 8 * * 1" },
  { label: "Every hour", cron: "0 * * * *" },
  { label: "First day of the month at 09:00", cron: "0 9 1 * *" },
];

function browserTimeZone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC";
  } catch {
    return "UTC";
  }
}

function timeZones(): string[] {
  try {
    return (Intl as unknown as { supportedValuesOf(k: string): string[] }).supportedValuesOf("timeZone");
  } catch {
    return ["UTC"];
  }
}

type Preview = { description: string; next_runs: number[] } | { error: string } | null;

/** Create (`schedule` unset) or edit a schedule. */
export function ScheduleDialog({
  ws,
  projects,
  isAdmin,
  schedule,
  open,
  onOpenChange,
  onSaved,
}: {
  ws: Workspace;
  projects: Project[];
  isAdmin: boolean;
  schedule?: Schedule;
  open: boolean;
  onOpenChange: (o: boolean) => void;
  onSaved: () => void;
}) {
  const { busy, run } = useAction();
  const [name, setName] = useState(schedule?.name ?? "");
  const [prompt, setPrompt] = useState(schedule?.prompt ?? "");
  const [cron, setCron] = useState(schedule?.cron ?? PRESETS[0].cron);
  const [timezone, setTimezone] = useState(schedule?.timezone ?? browserTimeZone());
  const [enabled, setEnabled] = useState(schedule?.enabled ?? true);
  const [fields, setFields] = useState(() => initialRunFields(ws, projects, schedule));
  const [preview, setPreview] = useState<Preview>(null);
  const zones = useMemo(() => timeZones(), []);
  const preset = PRESETS.find((p) => p.cron === cron.trim())?.cron ?? "custom";

  // Ask the daemon (the source of truth for cron rules) for the next runs.
  useEffect(() => {
    if (!open) return;
    const q = `cron=${encodeURIComponent(cron)}&timezone=${encodeURIComponent(timezone)}`;
    const id = setTimeout(() => {
      api<{ description: string; next_runs: number[] }>(`/schedules/preview?${q}`).then(
        (r) => setPreview(r),
        (e) => setPreview({ error: errorMessage(e) }),
      );
    }, 300);
    return () => clearTimeout(id);
  }, [cron, timezone, open]);

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const body = { name: name.trim(), prompt: prompt.trim(), cron: cron.trim(), timezone: timezone.trim(), enabled, ...runFieldsBody(fields) };
    const ok = await run(
      () => (schedule ? api(`/schedules/${schedule.id}`, "PUT", body) : api(`/workspaces/${ws.slug}/schedules`, "POST", body)),
      schedule ? "Schedule saved" : "Schedule created",
    );
    if (ok) {
      onOpenChange(false);
      onSaved();
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{schedule ? "Edit schedule" : "New schedule"}</DialogTitle>
          <DialogDescription>
            Queues a background task on a timetable.{" "}
            {schedule
              ? `It runs as ${schedule.created_by_name}, whose workspace role is checked on every run.`
              : "It runs as you, and your workspace role is checked on every run."}
          </DialogDescription>
        </DialogHeader>
        <form className="grid gap-4" onSubmit={submit}>
          <Field id="sc-name" label="Name" required value={name} onChange={(e) => setName(e.target.value)} placeholder="Nightly dependency check" />
          <div className="grid gap-1.5">
            <Label htmlFor="sc-prompt">What should Claude do each time?</Label>
            <Textarea id="sc-prompt" rows={4} required value={prompt} onChange={(e) => setPrompt(e.target.value)} />
          </div>
          <div className="grid gap-4 sm:grid-cols-2">
            <div className="grid gap-1.5">
              <Label htmlFor="sc-preset">When</Label>
              <NativeSelect id="sc-preset" value={preset} onChange={(e) => e.target.value !== "custom" && setCron(e.target.value)}>
                {PRESETS.map((p) => (
                  <option key={p.cron} value={p.cron}>
                    {p.label}
                  </option>
                ))}
                <option value="custom">Custom (cron)</option>
              </NativeSelect>
            </div>
            <div className="grid gap-1.5">
              <Label htmlFor="sc-cron">Cron</Label>
              <Input id="sc-cron" className="font-mono" value={cron} onChange={(e) => setCron(e.target.value)} placeholder="0 9 * * 1-5" />
            </div>
          </div>
          <div className="grid gap-1.5">
            <Label htmlFor="sc-tz">Timezone</Label>
            <Input id="sc-tz" list="sc-tz-list" value={timezone} onChange={(e) => setTimezone(e.target.value)} />
            <datalist id="sc-tz-list">
              {zones.map((z) => (
                <option key={z} value={z} />
              ))}
            </datalist>
          </div>
          <div className="rounded-md bg-muted px-3 py-2 text-xs">
            {preview === null ? (
              <span className="text-muted-foreground">Checking…</span>
            ) : "error" in preview ? (
              <span className="text-destructive">{preview.error}</span>
            ) : (
              <>
                <p className="font-medium">{preview.description}</p>
                <p className="mt-1 text-muted-foreground">
                  Next: {preview.next_runs.slice(0, 3).map((t) => new Date(t * 1000).toLocaleString()).join(" · ")}
                </p>
              </>
            )}
          </div>
          <RunFields id="sc" ws={ws} projects={projects} isAdmin={isAdmin} value={fields} onChange={setFields} />
          <label className="flex items-center gap-3 text-sm">
            <Switch checked={enabled} onCheckedChange={setEnabled} /> Enabled
          </label>
          <Button type="submit" disabled={busy || !name.trim() || !prompt.trim() || !fields.projectId || (preview !== null && "error" in preview)}>
            {schedule ? "Save" : "Create schedule"}
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}
