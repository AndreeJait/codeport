"use client";

import Link from "next/link";
import { useParams, usePathname, useRouter, useSearchParams } from "next/navigation";
import { GitBranch } from "lucide-react";
import { useSession } from "@/components/app/session";
import { useWorkspace } from "@/components/app/use-workspace";
import { PageHeader } from "@/components/app/form";
import { WorkspaceNav } from "@/components/app/workspace-nav";
import { ChangesPanel } from "@/components/project/changes-panel";
import { FilesPanel } from "@/components/project/files-panel";
import { Button } from "@/components/ui/button";
import { can } from "@/lib/types";
import { cn } from "@/lib/utils";

export default function ProjectPage() {
  const { slug, pid } = useParams<{ slug: string; pid: string }>();
  const params = useSearchParams();
  const router = useRouter();
  const pathname = usePathname();
  const { me } = useSession();
  const { ws, projects, error } = useWorkspace(slug);
  const tab = params.get("tab") === "changes" ? "changes" : "files";
  const task = params.get("task");

  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (!ws) return <p className="text-sm text-muted-foreground">Loading…</p>;
  const project = projects.find((p) => String(p.id) === pid);
  if (!project) return <p className="text-sm text-muted-foreground">This project is not part of the workspace.</p>;

  const base = `/workspaces/${slug}/projects/${pid}`;
  const go = (next: Record<string, string | null>) => {
    const q = new URLSearchParams(params.toString());
    for (const [k, v] of Object.entries(next)) {
      if (v === null) q.delete(k);
      else q.set(k, v);
    }
    router.replace(`${pathname}?${q}`);
  };

  return (
    <>
      <PageHeader title={project.name} description={project.path} />
      <WorkspaceNav slug={slug} canManage={can(ws.role, me.is_admin, "manage")} />
      {task && (
        <div className="flex flex-wrap items-center gap-2 rounded-lg border border-sky-500/40 bg-sky-500/5 px-3 py-2 text-sm">
          <GitBranch className="size-4 text-sky-600" />
          Showing the worktree of task #{task}.
          <Button size="sm" variant="ghost" className="ml-auto" onClick={() => go({ task: null })}>
            Show the project folder
          </Button>
          <Button size="sm" variant="ghost" render={<Link href={`/w/${slug}/tasks`} />}>
            Back to tasks
          </Button>
        </div>
      )}
      <div className="flex gap-1">
        {(["files", "changes"] as const).map((t) => (
          <Button
            key={t}
            size="sm"
            variant={tab === t ? "secondary" : "ghost"}
            className={cn(tab === t && "font-medium")}
            onClick={() => go({ tab: t === "files" ? null : t })}
          >
            {t === "files" ? "Files" : "Changes"}
          </Button>
        ))}
      </div>
      {tab === "files" ? (
        <FilesPanel key={`f${task}`} base={base} task={task} />
      ) : (
        <ChangesPanel key={`c${task}`} base={base} task={task} />
      )}
    </>
  );
}
