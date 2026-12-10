"use client";

import { useParams, useRouter } from "next/navigation";
import { useEffect, useState } from "react";
import { api } from "@/lib/api";
import { PERMISSION_MODES, type Project, type Role, type Workspace } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { useWorkspace } from "@/components/app/use-workspace";
import { Field, NativeSelect, PageHeader, useAction } from "@/components/app/form";
import { WorkspaceNav } from "@/components/app/workspace-nav";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";

const ROLES: Role[] = ["viewer", "editor", "owner"];

export default function WorkspaceSettingsPage() {
  const { slug } = useParams<{ slug: string }>();
  const router = useRouter();
  const { me, refresh } = useSession();
  const { ws, members, projects, error, reload } = useWorkspace(slug);
  const { busy, run } = useAction();
  const [allProjects, setAllProjects] = useState<Project[]>([]);
  useEffect(() => {
    if (me.is_admin) api<Project[]>("/admin/projects").then(setAllProjects).catch(() => undefined);
  }, [me.is_admin]);

  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (!ws) return <p className="text-sm text-muted-foreground">Loading…</p>;

  return (
    <>
      <PageHeader title={`${ws.name} · Settings`} description="Defaults for new Claude sessions, members and projects." />
      <WorkspaceNav slug={slug} canManage />

      <DefaultsForm
        key={JSON.stringify(ws)}
        ws={ws}
        busy={busy}
        onSave={(body) =>
          run(async () => {
            await api(`/workspaces/${slug}`, "PATCH", body);
            await reload();
            await refresh();
          }, "Saved")
        }
      />

      <Card>
        <CardHeader>
          <CardTitle>Members</CardTitle>
          <CardDescription>
            Viewers can look; editors can run sessions; owners manage the workspace. Editors can have Claude run any
            command on the server as the Codeport user, so only make someone an editor if you would give them a shell.
          </CardDescription>
        </CardHeader>
        <CardContent className="grid gap-4">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>User</TableHead>
                <TableHead>Role</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {members.map((m) => (
                <TableRow key={m.user_id}>
                  <TableCell>
                    {m.display_name || m.username} <span className="font-mono text-xs text-muted-foreground">{m.username}</span>
                  </TableCell>
                  <TableCell>
                    <NativeSelect
                      value={m.role}
                      disabled={busy}
                      onChange={(e) =>
                        run(async () => {
                          await api(`/workspaces/${slug}/members/${m.user_id}`, "PUT", { role: e.target.value });
                          await reload();
                        }, "Role updated")
                      }
                    >
                      {ROLES.map((r) => (
                        <option key={r}>{r}</option>
                      ))}
                    </NativeSelect>
                  </TableCell>
                  <TableCell className="text-right">
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() =>
                        run(async () => {
                          await api(`/workspaces/${slug}/members/${m.user_id}`, "DELETE");
                          if (m.user_id === me.id && !me.is_admin) {
                            await refresh();
                            router.replace("/");
                          } else await reload();
                        }, "Removed")
                      }
                    >
                      Remove
                    </Button>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
          <form
            className="flex flex-wrap items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              const form = e.currentTarget;
              const f = new FormData(form);
              run(async () => {
                await api(`/workspaces/${slug}/members`, "POST", { username: f.get("username"), role: f.get("role") });
                form.reset();
                await reload();
              }, "Member added");
            }}
          >
            <Field id="username" name="username" label="Add by username" required autoCapitalize="none" />
            <NativeSelect name="role" defaultValue="editor" aria-label="Role">
              {ROLES.map((r) => (
                <option key={r}>{r}</option>
              ))}
            </NativeSelect>
            <Button type="submit" variant="outline" disabled={busy}>
              Add
            </Button>
          </form>
        </CardContent>
      </Card>

      <Card>
        <CardHeader>
          <CardTitle>Projects</CardTitle>
          <CardDescription>
            {me.is_admin ? "Assign allowed folders to this workspace." : "Only administrators assign projects."}
          </CardDescription>
        </CardHeader>
        <CardContent className="grid gap-4">
          <ul className="divide-y">
            {projects.map((p) => (
              <li key={p.id} className="flex items-center gap-3 py-2">
                <span className="font-medium">{p.name}</span>
                <span className="flex-1 truncate font-mono text-xs text-muted-foreground">{p.path}</span>
                {me.is_admin && (
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => run(async () => { await api(`/workspaces/${slug}/projects/${p.id}`, "DELETE"); await reload(); }, "Unassigned")}
                  >
                    Unassign
                  </Button>
                )}
              </li>
            ))}
            {projects.length === 0 && <li className="py-2 text-sm text-muted-foreground">No projects assigned.</li>}
          </ul>
          {me.is_admin && (
            <form
              className="flex flex-wrap items-end gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                const id = new FormData(e.currentTarget).get("project");
                if (!id) return;
                run(async () => { await api(`/workspaces/${slug}/projects/${id}`, "PUT"); await reload(); }, "Assigned");
              }}
            >
              <NativeSelect name="project" aria-label="Project" className="min-w-64">
                {allProjects
                  .filter((p) => !projects.some((x) => x.id === p.id))
                  .map((p) => (
                    <option key={p.id} value={p.id}>
                      {p.name} — {p.path}
                    </option>
                  ))}
              </NativeSelect>
              <Button type="submit" variant="outline" disabled={busy}>
                Assign
              </Button>
            </form>
          )}
        </CardContent>
      </Card>
    </>
  );
}

const lines = (v: FormDataEntryValue | null) =>
  String(v ?? "")
    .split("\n")
    .map((s) => s.trim())
    .filter(Boolean);
const num = (v: FormDataEntryValue | null) => (String(v ?? "").trim() === "" ? null : Number(v));

/** Keyed by the workspace, so its switches reset when the saved values change. */
function DefaultsForm({ ws, busy, onSave }: { ws: Workspace; busy: boolean; onSave: (body: Record<string, unknown>) => void }) {
  const [allowBash, setAllowBash] = useState(ws.allow_bash);
  const [attribution, setAttribution] = useState(ws.attribution_enabled);
  const [require2fa, setRequire2fa] = useState(ws.require_2fa);
  return (
  <Card>
    <CardHeader>
      <CardTitle>Session defaults</CardTitle>
      <CardDescription>
        Rules use Claude Code permission syntax, one per line. &ldquo;Ask&rdquo; rules always prompt, even in
        acceptEdits mode.
      </CardDescription>
    </CardHeader>
    <CardContent>
      <form
        className="grid gap-4 sm:grid-cols-2"
        onSubmit={(e) => {
          e.preventDefault();
          const f = new FormData(e.currentTarget);
          onSave({
              name: f.get("name"),
              default_model: String(f.get("default_model") ?? "").trim() || null,
              default_permission_mode: f.get("default_permission_mode"),
              allow_bash: allowBash,
              attribution_enabled: attribution,
              require_2fa: require2fa,
              ask_rules: lines(f.get("ask_rules")),
              deny_rules: lines(f.get("deny_rules")),
              budget_usd_per_task: num(f.get("budget")),
              max_concurrent: num(f.get("max_concurrent")),
          });
        }}
      >
        <Field id="name" name="name" label="Name" defaultValue={ws.name} required />
        <Field id="default_model" name="default_model" label="Default model" defaultValue={ws.default_model ?? ""} placeholder="CLI default" />
        <div className="grid gap-1.5">
          <Label htmlFor="pm">Default permission mode</Label>
          <NativeSelect id="pm" name="default_permission_mode" defaultValue={ws.default_permission_mode}>
            {PERMISSION_MODES.map((m) => (
              <option key={m}>{m}</option>
            ))}
          </NativeSelect>
        </div>
        <Field id="budget" name="budget" label="Budget per task (USD)" type="number" min={0} step="0.01" defaultValue={ws.budget_usd_per_task ?? ""} placeholder="No limit" />
        <Field id="max_concurrent" name="max_concurrent" label="Max concurrent sessions" type="number" min={1} max={100} defaultValue={ws.max_concurrent ?? ""} placeholder="Global limit" />
        <div className="grid content-start gap-3 pt-6">
          {[
            ["Allow Bash", allowBash, setAllowBash],
            ["Co-author attribution in commits", attribution, setAttribution],
            ["Require 2FA for members", require2fa, setRequire2fa],
          ].map(([label, value, set]) => (
            <label key={label as string} className="flex items-center gap-2 text-sm">
              <Switch checked={value as boolean} onCheckedChange={(v) => (set as (b: boolean) => void)(v)} />
              {label as string}
            </label>
          ))}
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="ask_rules">Always ask</Label>
          <Textarea id="ask_rules" name="ask_rules" rows={4} className="font-mono text-xs" defaultValue={ws.ask_rules.join("\n")} />
        </div>
        <div className="grid gap-1.5">
          <Label htmlFor="deny_rules">Always deny</Label>
          <Textarea id="deny_rules" name="deny_rules" rows={4} className="font-mono text-xs" defaultValue={ws.deny_rules.join("\n")} />
        </div>
        <Button type="submit" disabled={busy} className="justify-self-start">
          Save defaults
        </Button>
      </form>
    </CardContent>
  </Card>
  );
}
