"use client";

import Link from "next/link";
import { useSession } from "@/components/app/session";
import { Badge } from "@/components/ui/badge";
import { Card, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";

export function WorkspaceCards() {
  const { me } = useSession();
  if (me.workspaces.length === 0) {
    return (
      <Card>
        <CardHeader>
          <CardTitle>No workspaces yet</CardTitle>
          <CardDescription>
            {me.is_admin ? (
              <>
                Allow a folder under <Link className="underline" href="/admin/folders">Folders</Link>, then create a
                workspace under <Link className="underline" href="/admin/workspaces">Workspaces</Link>.
              </>
            ) : (
              "Ask an administrator to add you to a workspace."
            )}
          </CardDescription>
        </CardHeader>
      </Card>
    );
  }
  return (
    <div className="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
      {me.workspaces.map((w) => (
        <Link key={w.slug} href={`/w/${w.slug}`}>
          <Card className="h-full transition-colors hover:bg-muted/50">
            <CardHeader>
              <CardTitle>{w.name}</CardTitle>
              <CardDescription className="flex items-center gap-2">
                <span className="font-mono">{w.slug}</span>
                <Badge variant="outline">{w.role ?? "admin"}</Badge>
              </CardDescription>
            </CardHeader>
          </Card>
        </Link>
      ))}
    </div>
  );
}
