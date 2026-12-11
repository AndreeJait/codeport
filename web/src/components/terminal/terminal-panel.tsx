"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { Plus, SquareTerminal, X } from "lucide-react";
import { toast } from "sonner";
import { api, errorMessage } from "@/lib/api";
import type { ProjectTerminals, TerminalInfo } from "@/lib/types";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { TerminalView } from "./terminal-view";

/**
 * The caller's terminals in one project. `selected` comes from the URL so a
 * terminal can be reopened from another device; `resume` starts a Claude
 * terminal for that session once.
 */
export function TerminalPanel({
  base,
  selected,
  resume,
  onSelect,
}: {
  /** `/workspaces/{slug}/projects/{pid}` */
  base: string;
  selected: string | null;
  resume: string | null;
  onSelect: (id: string | null, clearResume?: boolean) => void;
}) {
  const [data, setData] = useState<ProjectTerminals | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const resumed = useRef(false);

  const load = useCallback(
    () =>
      api<ProjectTerminals>(`${base}/terminals`).then(
        (d) => {
          setData(d);
          setError(null);
          return d;
        },
        (e) => {
          setError(errorMessage(e));
          return null;
        },
      ),
    [base],
  );
  useEffect(() => {
    void load();
  }, [load]);

  const open = useCallback(
    async (body: Record<string, unknown>) => {
      setBusy(true);
      try {
        const t = await api<TerminalInfo>(`${base}/terminals`, "POST", { cols: 100, rows: 30, ...body });
        await load();
        onSelect(t.id, true);
      } catch (e) {
        toast.error(errorMessage(e));
        if (body.session_id) onSelect(selected, true);
      } finally {
        setBusy(false);
      }
    },
    [base, load, onSelect, selected],
  );

  // "Continue in a terminal" from a session page.
  useEffect(() => {
    if (!resume || !data?.allowed || resumed.current) return;
    resumed.current = true;
    void open({ kind: "claude", session_id: resume });
  }, [resume, data, open]);

  async function close(t: TerminalInfo) {
    if (t.alive && !confirm(`Close "${t.title}"? Its program is ended.`)) return;
    try {
      await api(`/terminals/${t.id}`, "DELETE");
      if (selected === t.id) onSelect(null);
      await load();
    } catch (e) {
      toast.error(errorMessage(e));
    }
  }

  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (!data) return <p className="text-sm text-muted-foreground">Loading…</p>;
  const current = data.terminals.find((t) => t.id === selected) ?? null;

  if (!data.allowed && data.terminals.length === 0) {
    return (
      <p className="rounded-lg border border-dashed p-4 text-sm text-muted-foreground">
        {data.policy === "off"
          ? "Web terminals are turned off on this server."
          : data.policy === "admins"
            ? "Only admins can open terminals on this server."
            : "Only editors and owners of this workspace can open terminals."}
      </p>
    );
  }

  return (
    <div className="flex flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        {data.terminals.map((t) => (
          <div
            key={t.id}
            className={cn(
              "flex items-center gap-1 rounded-md border pl-2 text-sm",
              t.id === selected ? "border-foreground/40 bg-muted" : "border-border",
            )}
          >
            <button type="button" className="flex items-center gap-1.5 py-1" onClick={() => onSelect(t.id)}>
              <SquareTerminal className="size-3.5" />
              {t.title}
              {!t.alive && <Badge variant="secondary">exited</Badge>}
            </button>
            <Button size="icon" variant="ghost" className="size-7" aria-label={`Close ${t.title}`} onClick={() => close(t)}>
              <X className="size-3.5" />
            </Button>
          </div>
        ))}
        {data.allowed && (
          <>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => open({ kind: "shell" })}>
              <Plus className="size-4" /> New shell
            </Button>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => open({ kind: "claude" })}>
              <Plus className="size-4" /> New Claude
            </Button>
          </>
        )}
      </div>
      {current ? (
        <TerminalView key={current.id} id={current.id} onExit={() => void load()} />
      ) : (
        <p className="rounded-lg border border-dashed p-4 text-sm text-muted-foreground">
          {data.terminals.length > 0
            ? "Pick a terminal above."
            : "Open a shell or an interactive Claude in this project's folder. It runs as the server's user, keeps running when you leave the page, and you can reopen it from any device."}
        </p>
      )}
    </div>
  );
}
