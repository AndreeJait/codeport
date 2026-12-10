"use client";

import { useCallback, useEffect, useState } from "react";
import { GitBranch, RefreshCw } from "lucide-react";
import { api, ApiError, errorMessage } from "@/lib/api";
import type { GitDiff, GitFile, GitStatus } from "@/lib/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { DiffView } from "./diff-view";

const statusColor: Record<GitFile["status"], string> = {
  modified: "text-amber-600",
  added: "text-emerald-600",
  untracked: "text-emerald-600",
  deleted: "text-red-600",
  renamed: "text-sky-600",
  copied: "text-sky-600",
  conflicted: "text-red-600",
  type_changed: "text-amber-600",
};
const statusLetter: Record<GitFile["status"], string> = {
  modified: "M",
  added: "A",
  untracked: "U",
  deleted: "D",
  renamed: "R",
  copied: "C",
  conflicted: "!",
  type_changed: "T",
};

/** Uncommitted changes against HEAD, with a diff per file. */
export function ChangesPanel({ base, task }: { base: string; task: string | null }) {
  const q = task ? `task=${task}` : "";
  const [st, setSt] = useState<GitStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notRepo, setNotRepo] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [diff, setDiff] = useState<GitDiff | null>(null);
  const [split, setSplit] = useState(false);

  const load = useCallback(
    () =>
      api<GitStatus>(`${base}/git/status?${q}`).then(
        (s) => {
          setSt(s);
          setError(null);
        },
        (e) => {
          if (e instanceof ApiError && e.code === "not_a_repo") setNotRepo(true);
          else setError(errorMessage(e));
        },
      ),
    [base, q],
  );
  useEffect(() => {
    void load();
  }, [load]);

  function open(path: string) {
    setSelected(path);
    setDiff(null);
    api<GitDiff>(`${base}/git/diff?path=${encodeURIComponent(path)}&${q}`).then(setDiff, (e) => setError(errorMessage(e)));
  }

  if (notRepo) return <p className="text-sm text-muted-foreground">This folder is not a git repository.</p>;
  if (error && !st) return <p className="text-sm text-destructive">{error}</p>;
  if (!st) return <p className="text-sm text-muted-foreground">Loading…</p>;

  const counted = st.files.filter((f) => f.additions != null);
  const added = counted.reduce((n, f) => n + (f.additions ?? 0), 0);
  const removed = counted.reduce((n, f) => n + (f.deletions ?? 0), 0);
  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <GitBranch className="size-4 text-muted-foreground" />
        <span className="font-medium">{st.branch ?? "detached HEAD"}</span>
        {st.head && <span className="font-mono text-xs text-muted-foreground">{st.head.slice(0, 8)}</span>}
        {st.upstream && (
          <span className="text-xs text-muted-foreground">
            {st.upstream} · {st.ahead} ahead, {st.behind} behind
          </span>
        )}
        <span className="text-xs text-muted-foreground">
          {st.files.length} {st.files.length === 1 ? "file" : "files"}
          {counted.length > 0 && (
            <>
              {" · "}
              <span className="text-emerald-600">+{added}</span> <span className="text-red-600">-{removed}</span>
            </>
          )}
        </span>
        <Button size="sm" variant="ghost" className="ml-auto" onClick={() => void load()}>
          <RefreshCw className="size-3.5" /> Refresh
        </Button>
      </div>
      {st.files.length === 0 ? (
        <p className="text-sm text-muted-foreground">No uncommitted changes.</p>
      ) : (
        <div className="grid gap-3 md:grid-cols-[minmax(12rem,20rem)_1fr]">
          <ul className="max-h-[70vh] overflow-auto rounded-lg border p-1 text-sm">
            {st.files.map((f) => (
              <li key={f.path}>
                <button
                  type="button"
                  onClick={() => open(f.path)}
                  className={cn(
                    "flex w-full items-center gap-2 rounded px-2 py-1 text-left hover:bg-muted",
                    selected === f.path && "bg-muted",
                  )}
                  title={f.orig_path ? `${f.orig_path} → ${f.path}` : f.path}
                >
                  <span className={cn("w-3 shrink-0 font-mono text-xs font-bold", statusColor[f.status])}>{statusLetter[f.status]}</span>
                  <span className="min-w-0 flex-1 truncate font-mono text-xs">{f.path}</span>
                  {f.additions != null && <span className="text-xs text-emerald-600">+{f.additions}</span>}
                  {f.deletions != null && <span className="text-xs text-red-600">-{f.deletions}</span>}
                </button>
              </li>
            ))}
          </ul>
          <div className="min-w-0 rounded-lg border">
            {!selected ? (
              <p className="p-6 text-center text-sm text-muted-foreground">Pick a file to see its changes.</p>
            ) : !diff ? (
              <p className="p-6 text-center text-sm text-muted-foreground">{error ?? "Loading…"}</p>
            ) : (
              <>
                <div className="flex items-center gap-2 border-b px-3 py-2">
                  <span className="truncate font-mono text-xs">{diff.path}</span>
                  {st.files.find((f) => f.path === diff.path)?.staged && <Badge variant="outline">staged</Badge>}
                  <div className="ml-auto flex gap-1">
                    <Button size="sm" variant={split ? "ghost" : "secondary"} onClick={() => setSplit(false)}>
                      Unified
                    </Button>
                    <Button size="sm" variant={split ? "secondary" : "ghost"} onClick={() => setSplit(true)}>
                      Split
                    </Button>
                  </div>
                </div>
                {diff.too_large ? (
                  <p className="p-6 text-center text-sm text-muted-foreground">This diff is too large to show.</p>
                ) : diff.binary ? (
                  <p className="p-6 text-center text-sm text-muted-foreground">Binary file changed.</p>
                ) : (
                  <div className="max-h-[70vh] overflow-auto">
                    <DiffView patch={diff.patch} split={split} />
                  </div>
                )}
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
