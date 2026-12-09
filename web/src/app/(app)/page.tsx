import { connection } from "next/server";
import { Suspense } from "react";
import { Badge } from "@/components/ui/badge";
import { getDaemonHealth } from "@/lib/daemon";
import { PageHeader } from "@/components/app/form";
import { WorkspaceCards } from "./workspace-cards";

export default function DashboardPage() {
  return (
    <>
      <PageHeader title="Dashboard" description="Your workspaces. Open one to see its Claude sessions or start a new one.">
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
