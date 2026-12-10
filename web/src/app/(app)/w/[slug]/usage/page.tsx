"use client";

import { useParams } from "next/navigation";
import { can } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { useWorkspace } from "@/components/app/use-workspace";
import { PageHeader } from "@/components/app/form";
import { WorkspaceNav } from "@/components/app/workspace-nav";
import { UsageReport } from "@/components/usage/usage-report";

export default function WorkspaceUsagePage() {
  const { slug } = useParams<{ slug: string }>();
  const { me } = useSession();
  const { ws, error } = useWorkspace(slug);
  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (!ws) return <p className="text-sm text-muted-foreground">Loading…</p>;
  return (
    <>
      <PageHeader title={`${ws.name} · Usage`} description="Claude usage in this workspace's projects." />
      <WorkspaceNav slug={slug} canManage={can(ws.role, me.is_admin, "manage")} />
      <UsageReport path={`/workspaces/${slug}/usage`} groups={["user", "project", "day"]} />
    </>
  );
}
