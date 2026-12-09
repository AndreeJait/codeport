"use client";

import { useCallback, useEffect, useState } from "react";
import { ChevronRight, Folder, FolderGit2 } from "lucide-react";
import { api } from "@/lib/api";
import type { Browse, Project, Root } from "@/lib/types";
import { Field, PageHeader, useAction } from "@/components/app/form";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";

export default function FoldersPage() {
  const [roots, setRoots] = useState<Root[]>([]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [browsing, setBrowsing] = useState<{ root: Root; data: Browse } | null>(null);
  const { busy, run } = useAction();

  const load = useCallback(
    () =>
      Promise.all([api<Root[]>("/admin/roots"), api<Project[]>("/admin/projects")]).then(([r, p]) => {
        setRoots(r);
        setProjects(p);
      }),
    [],
  );
  useEffect(() => {
    load().catch(() => undefined);
  }, [load]);

  const browse = (root: Root, rel = "") =>
    run(async () => setBrowsing({ root, data: await api<Browse>(`/admin/roots/${root.id}/browse?path=${encodeURIComponent(rel)}`) }));
  const relOf = (path: string, root: Root) => path.slice(root.path.length).replace(/^\//, "");

  return (
    <>
      <PageHeader
        title="Folders"
        description="Level 1: folders Claude may use at all. Level 2: projects inside them, assigned to workspaces."
      />
      <Card>
        <CardHeader>
          <CardTitle>Allowed folders</CardTitle>
          <CardDescription>
            Must be mounted into the daemon container at the same path (see CODEPORT_PROJECTS_ROOT). Your home folder
            itself, system folders and folders holding credentials are refused.
          </CardDescription>
        </CardHeader>
        <CardContent className="grid gap-4">
          {roots.map((r) => (
            <div key={r.id} className="flex flex-wrap items-center gap-3 rounded-lg border p-3">
              <Switch
                checked={r.enabled}
                aria-label={`Enable ${r.path}`}
                onCheckedChange={(enabled) => run(async () => { await api(`/admin/roots/${r.id}`, "PATCH", { enabled }); await load(); })}
              />
              <div className="min-w-0 flex-1">
                <div className="font-medium">{r.label || r.path}</div>
                <div className="truncate font-mono text-xs text-muted-foreground">{r.path}</div>
              </div>
              {!r.exists && <Badge variant="destructive">not mounted</Badge>}
              <Button size="sm" variant="outline" disabled={!r.exists || !r.enabled} onClick={() => browse(r)}>
                Browse
              </Button>
              <Button size="sm" variant="ghost" onClick={() => run(async () => { await api(`/admin/roots/${r.id}`, "DELETE"); setBrowsing(null); await load(); }, "Removed")}>
                Remove
              </Button>
            </div>
          ))}
          <form
            className="flex flex-wrap items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              const form = e.currentTarget;
              const f = new FormData(form);
              run(async () => {
                await api("/admin/roots", "POST", { path: f.get("path"), label: f.get("label") });
                form.reset();
                await load();
              }, "Folder allowed");
            }}
          >
            <Field id="root_path" name="path" label="Absolute path" placeholder="/home/alice/workspace" className="min-w-72 flex-1" required />
            <Field id="root_label" name="label" label="Label" />
            <Button type="submit" disabled={busy}>
              Allow folder
            </Button>
          </form>
        </CardContent>
      </Card>

      {browsing && (
        <Card>
          <CardHeader>
            <CardTitle className="flex flex-wrap items-center gap-1 font-mono text-sm">
              <button className="hover:underline" onClick={() => browse(browsing.root)}>
                {browsing.root.label || browsing.root.path}
              </button>
              {browsing.data.rel
                .split("/")
                .filter(Boolean)
                .map((part, i, all) => (
                  <span key={i} className="flex items-center gap-1">
                    <ChevronRight className="size-3" />
                    <button className="hover:underline" onClick={() => browse(browsing.root, all.slice(0, i + 1).join("/"))}>
                      {part}
                    </button>
                  </span>
                ))}
            </CardTitle>
            <CardDescription>Open a folder, or make it a project.</CardDescription>
          </CardHeader>
          <CardContent>
            <ul className="divide-y">
              {browsing.data.entries.length === 0 && <li className="py-2 text-sm text-muted-foreground">No subfolders.</li>}
              {browsing.data.entries.map((e) => (
                <li key={e.path} className="flex items-center gap-2 py-1.5">
                  {e.project_id ? <FolderGit2 className="size-4" /> : <Folder className="size-4 text-muted-foreground" />}
                  <button className="flex-1 text-left text-sm hover:underline" onClick={() => browse(browsing.root, relOf(e.path, browsing.root))}>
                    {e.name}
                  </button>
                  {e.project_id ? (
                    <Badge variant="outline">project</Badge>
                  ) : (
                    <Button
                      size="xs"
                      variant="outline"
                      disabled={busy}
                      onClick={() =>
                        run(async () => {
                          await api("/admin/projects", "POST", { path: e.path });
                          await load();
                          await browse(browsing.root, browsing.data.rel);
                        }, `${e.name} is now a project`)
                      }
                    >
                      Make project
                    </Button>
                  )}
                </li>
              ))}
            </ul>
          </CardContent>
        </Card>
      )}

      <Card>
        <CardHeader>
          <CardTitle>Projects</CardTitle>
          <CardDescription>Assign projects to workspaces in each workspace&rsquo;s settings.</CardDescription>
        </CardHeader>
        <CardContent>
          <ul className="divide-y">
            {projects.length === 0 && <li className="py-2 text-sm text-muted-foreground">No projects yet.</li>}
            {projects.map((p) => (
              <li key={p.id} className="flex items-center gap-3 py-2">
                <span className="font-medium">{p.name}</span>
                <span className="flex-1 truncate font-mono text-xs text-muted-foreground">{p.path}</span>
                <Button size="sm" variant="ghost" onClick={() => run(async () => { await api(`/admin/projects/${p.id}`, "DELETE"); await load(); }, "Project removed")}>
                  Remove
                </Button>
              </li>
            ))}
          </ul>
        </CardContent>
      </Card>
    </>
  );
}
