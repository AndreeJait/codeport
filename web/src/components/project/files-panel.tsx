"use client";

import { useCallback, useEffect, useState } from "react";
import { ChevronDown, ChevronRight, File, FileWarning, Folder, Link2 } from "lucide-react";
import { api, errorMessage } from "@/lib/api";
import type { FileView, Tree } from "@/lib/types";
import { cn } from "@/lib/utils";

function size(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

/** Folder tree (loaded one level at a time) and a read-only file viewer. */
export function FilesPanel({ base, task }: { base: string; task: string | null }) {
  const q = task ? `&task=${task}` : "";
  const [dirs, setDirs] = useState<Record<string, Tree>>({});
  const [open, setOpen] = useState<Set<string>>(new Set([""]));
  const [file, setFile] = useState<FileView | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const loadDir = useCallback(
    (path: string) =>
      api<Tree>(`${base}/tree?path=${encodeURIComponent(path)}${q}`).then(
        (t) => setDirs((d) => ({ ...d, [path]: t })),
        (e) => setError(errorMessage(e)),
      ),
    [base, q],
  );
  useEffect(() => {
    void loadDir("");
  }, [loadDir]);

  function toggle(path: string) {
    const next = new Set(open);
    if (next.has(path)) next.delete(path);
    else {
      next.add(path);
      if (!dirs[path]) void loadDir(path);
    }
    setOpen(next);
  }

  function show(path: string) {
    setSelected(path);
    setFile(null);
    api<FileView>(`${base}/file?path=${encodeURIComponent(path)}${q}`).then(setFile, (e) => {
      setFile(null);
      setError(errorMessage(e));
    });
  }

  function level(path: string, depth: number): React.ReactNode {
    const t = dirs[path];
    if (!t) return <p className="py-1 text-xs text-muted-foreground" style={{ paddingLeft: depth * 12 + 8 }}>Loading…</p>;
    return (
      <>
        {t.entries.map((e) => {
          const p = path ? `${path}/${e.name}` : e.name;
          const isDir = e.kind === "dir";
          const Icon = isDir ? Folder : e.kind === "symlink" ? Link2 : File;
          return (
            <div key={p}>
              <button
                type="button"
                onClick={() => (isDir ? toggle(p) : show(p))}
                className={cn(
                  "flex w-full items-center gap-1.5 rounded px-2 py-0.5 text-left text-sm hover:bg-muted",
                  selected === p && "bg-muted font-medium",
                )}
                style={{ paddingLeft: depth * 12 + 8 }}
              >
                {isDir ? (
                  open.has(p) ? <ChevronDown className="size-3.5 shrink-0" /> : <ChevronRight className="size-3.5 shrink-0" />
                ) : (
                  <span className="w-3.5 shrink-0" />
                )}
                <Icon className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="truncate">{e.name}</span>
              </button>
              {isDir && open.has(p) && level(p, depth + 1)}
            </div>
          );
        })}
        {t.truncated && <p className="px-2 text-xs text-muted-foreground">Only the first 5000 entries are shown.</p>}
      </>
    );
  }

  return (
    <div className="grid gap-3 md:grid-cols-[minmax(12rem,18rem)_1fr]">
      <div className="max-h-[70vh] overflow-auto rounded-lg border p-1">
        {level("", 0)}
      </div>
      <div className="min-w-0 rounded-lg border">
        {error && (
          <p className="flex items-center gap-2 border-b p-3 text-sm text-destructive">
            <FileWarning className="size-4" /> {error}
            <button type="button" className="ml-auto text-xs underline" onClick={() => setError(null)}>
              Dismiss
            </button>
          </p>
        )}
        {!selected ? (
          <p className="p-6 text-center text-sm text-muted-foreground">Pick a file to view it.</p>
        ) : !file ? (
          !error && <p className="p-6 text-center text-sm text-muted-foreground">Loading…</p>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2 text-xs text-muted-foreground">
              <span className="font-mono text-foreground">{file.path}</span>
              <span>{size(file.size)}</span>
              {file.truncated && <span>· showing the first 1 MB</span>}
            </div>
            {file.binary ? (
              <p className="p-6 text-center text-sm text-muted-foreground">Binary file, not shown.</p>
            ) : (
              <div className="max-h-[70vh] overflow-auto">
                <table className="w-full border-collapse font-mono text-xs leading-5">
                  <tbody>
                    {(file.content ?? "").replace(/\n$/, "").split("\n").map((line, i) => (
                      <tr key={i}>
                        <td className="w-10 pr-2 text-right align-top text-muted-foreground/70 select-none">{i + 1}</td>
                        <td className="pr-3 whitespace-pre-wrap break-all">{line}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </>
        )}
      </div>
    </div>
  );
}
