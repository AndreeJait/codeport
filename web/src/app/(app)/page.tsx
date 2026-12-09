import { connection } from "next/server";
import { Suspense } from "react";
import { Badge } from "@/components/ui/badge";
import { getDaemonHealth } from "@/lib/daemon";
import { PageHeader } from "@/components/app/form";
import { WorkspaceCards } from "./workspace-cards";

export default function DashboardPage() {
  return (
    <>
      <PageHeader title="Dashboard" description="Your workspaces. Sessions and tasks arrive in the next phase.">
        <Suspense fallback={<Badge variant="outline">Checking…</Badge>}>
          <DaemonStatus />
        </Suspense>
      </PageHeader>
      <WorkspaceCards />
    </>
  );
}

async function DaemonStatus() {
  await connection();
  const health = await getDaemonHealth();
  return health.ok ? (
    <Badge variant="outline">Daemon v{health.version}</Badge>
  ) : (
    <Badge variant="destructive">Daemon unreachable</Badge>
  );
}
