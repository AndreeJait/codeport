"use client";

import { useCallback, useEffect, useState } from "react";
import { api, formatTime } from "@/lib/api";
import type { AuditEntry } from "@/lib/types";
import { NativeSelect, PageHeader, useAction } from "@/components/app/form";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";

const FILTERS = [
  ["", "All events"],
  ["auth", "Sign-in"],
  ["me", "Account changes"],
  ["user", "User management"],
  ["workspace", "Workspaces"],
  ["root", "Folders"],
  ["project", "Projects"],
  ["settings", "Settings"],
  ["cli", "Server CLI"],
] as const;

export default function AuditPage() {
  const [action, setAction] = useState("");
  const [rows, setRows] = useState<AuditEntry[]>([]);
  const [next, setNext] = useState<number | null>(null);
  const { busy, run } = useAction();

  const load = useCallback(
    (before?: number) =>
      run(async () => {
        const q = new URLSearchParams({ limit: "100" });
        if (action) q.set("action", action);
        if (before) q.set("before", String(before));
        const page = await api<{ entries: AuditEntry[]; next_before: number | null }>(`/admin/audit?${q}`);
        setRows((prev) => (before ? [...prev, ...page.entries] : page.entries));
        setNext(page.next_before);
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [action],
  );
  useEffect(() => {
    load();
  }, [load]);

  return (
    <>
      <PageHeader title="Audit log" description="Sign-ins, account and permission changes. Newest first.">
        <NativeSelect value={action} onChange={(e) => setAction(e.target.value)} aria-label="Filter">
          {FILTERS.map(([v, l]) => (
            <option key={v} value={v}>
              {l}
            </option>
          ))}
        </NativeSelect>
      </PageHeader>
      <Card>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Time</TableHead>
                <TableHead>User</TableHead>
                <TableHead>Action</TableHead>
                <TableHead>Target</TableHead>
                <TableHead>IP</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((r) => (
                <TableRow key={r.id}>
                  <TableCell className="whitespace-nowrap">{formatTime(r.at)}</TableCell>
                  <TableCell>{r.username ?? "—"}</TableCell>
                  <TableCell className="font-mono text-xs" title={r.payload ? JSON.stringify(r.payload) : undefined}>
                    {r.action}
                  </TableCell>
                  <TableCell className="max-w-64 truncate font-mono text-xs">{r.target ?? ""}</TableCell>
                  <TableCell className="font-mono text-xs">{r.ip ?? ""}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
          {next && (
            <Button variant="outline" className="mt-4" disabled={busy} onClick={() => load(next)}>
              Load older
            </Button>
          )}
        </CardContent>
      </Card>
    </>
  );
}
