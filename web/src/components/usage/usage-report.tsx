"use client";

import { useEffect, useState } from "react";
import { api, errorMessage, usd } from "@/lib/api";
import type { UsageRow } from "@/lib/types";
import { NativeSelect } from "@/components/app/form";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";

const LABELS: Record<string, string> = { user: "User", project: "Project", workspace: "Workspace", day: "Day" };

function tokens(n: number): string {
  if (n >= 1e9) return `${(n / 1e9).toFixed(1)}B`;
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e3) return `${(n / 1e3).toFixed(1)}k`;
  return String(n);
}

/** Usage grouped by user, project, workspace or day, for a period. */
export function UsageReport({ path, groups }: { path: string; groups: string[] }) {
  const [by, setBy] = useState(groups[0]);
  const [days, setDays] = useState("30");
  const [rows, setRows] = useState<UsageRow[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let current = true;
    api<UsageRow[]>(`${path}?by=${by}&days=${days}`).then(
      (r) => {
        if (!current) return;
        setRows(r);
        setError(null);
      },
      (e) => {
        if (current) setError(errorMessage(e));
      },
    );
    return () => {
      current = false;
    };
  }, [path, by, days]);

  const total = rows?.reduce(
    (t, r) => ({
      sessions: t.sessions + r.sessions,
      out: t.out + r.output_tokens,
      cost: t.cost + (r.cost_usd ?? 0),
      unknown: t.unknown + r.sessions_without_cost,
    }),
    { sessions: 0, out: 0, cost: 0, unknown: 0 },
  );

  return (
    <Card>
      <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-2">
        <div className="space-y-1">
          <CardTitle>Usage</CardTitle>
          <CardDescription>
            Tokens come from the Claude transcripts. Cost is known for sessions run through Codeport, and for sessions whose
            transcript records it.
          </CardDescription>
        </div>
        <div className="flex gap-2">
          <NativeSelect value={by} onChange={(e) => setBy(e.target.value)} aria-label="Group by">
            {groups.map((g) => (
              <option key={g} value={g}>
                By {LABELS[g].toLowerCase()}
              </option>
            ))}
          </NativeSelect>
          <NativeSelect value={days} onChange={(e) => setDays(e.target.value)} aria-label="Period">
            <option value="7">Last 7 days</option>
            <option value="30">Last 30 days</option>
            <option value="90">Last 90 days</option>
            <option value="365">Last year</option>
          </NativeSelect>
        </div>
      </CardHeader>
      <CardContent>
        {error && <p className="text-sm text-destructive">{error}</p>}
        {!rows ? (
          <p className="text-sm text-muted-foreground">Loading…</p>
        ) : rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">No sessions in this period.</p>
        ) : (
          <>
            {total && (
              <p className="mb-3 text-sm">
                <span className="font-medium">{total.sessions}</span> sessions ·{" "}
                <span className="font-medium">{tokens(total.out)}</span> output tokens ·{" "}
                <span className="font-medium">{usd(total.cost)}</span>
                {total.unknown > 0 && (
                  <span className="text-muted-foreground"> (plus {total.unknown} sessions without a known cost)</span>
                )}
              </p>
            )}
            <div className="overflow-x-auto">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>{LABELS[by]}</TableHead>
                    <TableHead className="text-right">Sessions</TableHead>
                    <TableHead className="text-right">Messages</TableHead>
                    <TableHead className="text-right">Input</TableHead>
                    <TableHead className="text-right">Output</TableHead>
                    <TableHead className="text-right">Cache read</TableHead>
                    <TableHead className="text-right">Cost</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {rows.map((r) => (
                    <TableRow key={r.key ?? "-"}>
                      <TableCell className="font-medium">
                        {r.key ?? <span className="text-muted-foreground">{by === "user" ? "Outside Codeport" : "—"}</span>}
                      </TableCell>
                      <TableCell className="text-right">{r.sessions}</TableCell>
                      <TableCell className="text-right">{r.messages}</TableCell>
                      <TableCell className="text-right">{tokens(r.input_tokens + r.cache_write_tokens)}</TableCell>
                      <TableCell className="text-right">{tokens(r.output_tokens)}</TableCell>
                      <TableCell className="text-right">{tokens(r.cache_read_tokens)}</TableCell>
                      <TableCell className="text-right">
                        {r.cost_usd != null ? usd(r.cost_usd) : "—"}
                        {r.cost_usd != null && r.sessions_without_cost > 0 && (
                          <span className="text-xs text-muted-foreground"> +{r.sessions_without_cost} unknown</span>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          </>
        )}
      </CardContent>
    </Card>
  );
}
