"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { FolderGit2 } from "lucide-react";
import { useSession } from "@/components/app/session";
import { useWorkspace } from "@/components/app/use-workspace";
import { PageHeader } from "@/components/app/form";
import { WorkspaceNav } from "@/components/app/workspace-nav";
import { SessionList } from "@/components/session/session-list";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { can } from "@/lib/types";

export default function WorkspacePage() {
  const { slug } = useParams<{ slug: string }>();
  const { me } = useSession();
  const { ws, members, projects, error } = useWorkspace(slug);
  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (!ws) return <p className="text-sm text-muted-foreground">Loading…</p>;
  return (
    <>
      <PageHeader title={ws.name} description={`Your role: ${ws.role ?? "admin"}`} />
      <WorkspaceNav slug={slug} canManage={can(ws.role, me.is_admin, "manage")} />
      <SessionList ws={ws} projects={projects} canOperate={can(ws.role, me.is_admin, "operate")} isAdmin={me.is_admin} />
      <Card>
        <CardHeader>
          <CardTitle>Projects</CardTitle>
          <CardDescription>Folders this workspace can work in. Open one to browse its files and changes.</CardDescription>
        </CardHeader>
        <CardContent>
          {projects.length === 0 ? (
            <p className="text-sm text-muted-foreground">
              No projects yet. {me.is_admin ? "Assign one in Settings." : "An administrator assigns projects."}
            </p>
          ) : (
            <ul className="divide-y">
              {projects.map((p) => (
                <li key={p.id}>
                  <Link href={`/w/${slug}/p/${p.id}`} className="flex items-center gap-3 py-2 hover:bg-muted/40">
                    <FolderGit2 className="size-4 text-muted-foreground" />
                    <span className="font-medium">{p.name}</span>
                    <span className="truncate font-mono text-xs text-muted-foreground">{p.path}</span>
                  </Link>
                </li>
              ))}
            </ul>
          )}
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle>Members</CardTitle>
        </CardHeader>
        <CardContent className="flex flex-wrap gap-2">
          {members.map((m) => (
            <Badge key={m.user_id} variant="outline">
              {m.display_name || m.username} · {m.role}
            </Badge>
          ))}
        </CardContent>
      </Card>
    </>
  );
}
