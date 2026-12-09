import { connection } from "next/server";
import { Suspense } from "react";
import { Badge } from "@/components/ui/badge";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { getDaemonHealth } from "@/lib/daemon";

export default function Home() {
  return (
    <main className="mx-auto flex min-h-svh max-w-xl flex-col justify-center gap-6 p-6">
      <div className="space-y-1">
        <h1 className="text-2xl font-semibold tracking-tight">Codeport</h1>
        <p className="text-sm text-muted-foreground">
          Self-hosted control panel for Claude Code.
        </p>
      </div>
      <Card>
        <CardHeader>
          <CardTitle>System status</CardTitle>
          <CardDescription>Connection between the web app and the daemon.</CardDescription>
        </CardHeader>
        <CardContent>
          <Suspense fallback={<Badge variant="outline">Checking…</Badge>}>
            <DaemonStatus />
          </Suspense>
        </CardContent>
      </Card>
    </main>
  );
}

async function DaemonStatus() {
  await connection();
  const health = await getDaemonHealth();
  return health.ok ? (
    <div className="flex items-center gap-2 text-sm">
      <Badge>Daemon online</Badge>
      <span className="text-muted-foreground">v{health.version}</span>
    </div>
  ) : (
    <div className="flex items-center gap-2 text-sm">
      <Badge variant="destructive">Daemon unreachable</Badge>
      <span className="text-muted-foreground">{health.error}</span>
    </div>
  );
}
