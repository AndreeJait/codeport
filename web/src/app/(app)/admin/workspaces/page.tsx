"use client";

import Link from "next/link";
import { useCallback, useEffect, useState } from "react";
import { api, formatTime } from "@/lib/api";
import type { Workspace } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { Field, PageHeader, useAction } from "@/components/app/form";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";

const slugify = (s: string) =>
  s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 40);

export default function AdminWorkspacesPage() {
  const { refresh } = useSession();
  const [list, setList] = useState<Workspace[]>([]);
  const [slug, setSlug] = useState("");
  const [del, setDel] = useState<Workspace | null>(null);
  const { busy, run } = useAction();
  const load = useCallback(() => api<Workspace[]>("/workspaces").then(setList), []);
  useEffect(() => {
    load().catch(() => undefined);
  }, [load]);

  return (
    <>
      <PageHeader title="Workspaces" description="Teams that share projects and Claude sessions." />
      <Card>
        <CardHeader>
          <CardTitle>New workspace</CardTitle>
          <CardDescription>Optionally name a first owner; owners then add members themselves.</CardDescription>
        </CardHeader>
        <CardContent>
          <form
            className="flex flex-wrap items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              const form = e.currentTarget;
              const f = new FormData(form);
              run(async () => {
                await api("/workspaces", "POST", {
                  name: f.get("name"),
                  slug: f.get("slug"),
                  owner: String(f.get("owner") ?? "").trim() || null,
                });
                form.reset();
                setSlug("");
                await Promise.all([load(), refresh()]);
              }, "Workspace created");
            }}
          >
            <Field id="ws_name" name="name" label="Name" required onChange={(e) => setSlug(slugify(e.target.value))} />
            <Field id="ws_slug" name="slug" label="Slug" value={slug} onChange={(e) => setSlug(e.target.value)} required />
            <Field id="ws_owner" name="owner" label="Owner (username)" autoCapitalize="none" />
            <Button type="submit" disabled={busy}>
              Create
            </Button>
          </form>
        </CardContent>
      </Card>
      <Card>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Workspace</TableHead>
                <TableHead>Mode</TableHead>
                <TableHead>Created</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {list.map((w) => (
                <TableRow key={w.slug}>
                  <TableCell>
                    <Link href={`/w/${w.slug}/settings`} className="font-medium hover:underline">
                      {w.name}
                    </Link>{" "}
                    <span className="font-mono text-xs text-muted-foreground">{w.slug}</span>
                  </TableCell>
                  <TableCell className="font-mono text-xs">{w.default_permission_mode}</TableCell>
                  <TableCell>{formatTime(w.created_at)}</TableCell>
                  <TableCell className="text-right">
                    <Button size="sm" variant="ghost" onClick={() => setDel(w)}>
                      Delete
                    </Button>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </CardContent>
      </Card>
      <Dialog open={del !== null} onOpenChange={(o) => !o && setDel(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>Delete {del?.name}?</DialogTitle>
            <DialogDescription>
              Members lose access to its projects. Project folders and Claude transcripts are not touched.
            </DialogDescription>
          </DialogHeader>
          <Button
            variant="destructive"
            disabled={busy}
            onClick={() =>
              del &&
              run(async () => {
                await api(`/workspaces/${del.slug}`, "DELETE");
                setDel(null);
                await Promise.all([load(), refresh()]);
              }, "Workspace deleted")
            }
          >
            Delete workspace
          </Button>
        </DialogContent>
      </Dialog>
    </>
  );
}
