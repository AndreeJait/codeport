"use client";

import Link from "next/link";
import { useParams } from "next/navigation";
import { useCallback, useEffect, useReducer, useRef, useState } from "react";
import { CircleStop, Send, Square, SquareTerminal } from "lucide-react";
import { api, errorMessage, usd } from "@/lib/api";
import type { History, Member, SessionDetail } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { useAction } from "@/components/app/form";
import { ConversationView } from "@/components/session/conversation-view";
import { empty, reduce } from "@/components/session/conversation";
import { PermissionCard } from "@/components/session/permission-card";
import { useLiveSession } from "@/components/session/use-live";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Textarea } from "@/components/ui/textarea";

const PAGE = 100;

export default function SessionPage() {
  const { sid } = useParams<{ sid: string }>();
  const { me } = useSession();
  const [detail, setDetail] = useState<SessionDetail | null>(null);
  const [members, setMembers] = useState<Member[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [conv, dispatch] = useReducer(reduce, empty);
  const [text, setText] = useState("");
  const { busy, run } = useAction();
  const bottom = useRef<HTMLDivElement>(null);
  const stick = useRef(true);

  const loadHistory = useCallback(
    () =>
      Promise.all([
        api<SessionDetail>(`/sessions/${sid}`),
        api<History>(`/sessions/${sid}/messages?limit=${PAGE}`),
      ]).then(([d, h]) => {
        setDetail(d);
        dispatch({ type: "history", entries: h.entries, start: h.start, sentBy: h.sent_by });
        return d;
      }),
    [sid],
  );

  useEffect(() => {
    loadHistory().then(
      (d) =>
        api<Member[]>(`/workspaces/${d.workspace}/members`).then(setMembers, () => {
          /* names are optional */
        }),
      (e) => setError(errorMessage(e)),
    );
  }, [loadHistory]);

  const live = useLiveSession(
    sid,
    (event) => {
      dispatch({ type: "live", event });
      // A finished turn may have changed the title, cost or counts.
      if (event.kind === "claude" && event.data.type === "result") {
        api<SessionDetail>(`/sessions/${sid}`).then(setDetail, () => {});
      }
    },
    () => void loadHistory(),
  );

  // Follow new output while the user is at the bottom.
  useEffect(() => {
    const onScroll = () => {
      stick.current = window.innerHeight + window.scrollY >= document.body.scrollHeight - 120;
    };
    window.addEventListener("scroll", onScroll, { passive: true });
    return () => window.removeEventListener("scroll", onScroll);
  }, []);
  useEffect(() => {
    if (stick.current) bottom.current?.scrollIntoView({ block: "end" });
  }, [conv, live.state]);

  async function loadEarlier() {
    await run(async () => {
      const h = await api<History>(`/sessions/${sid}/messages?before=${conv.start}&limit=${PAGE}`);
      dispatch({ type: "earlier", entries: h.entries, start: h.start, sentBy: h.sent_by });
    });
  }

  async function send() {
    const body = text.trim();
    if (!body) return;
    const wasAlive = live.state?.alive;
    const ok = await run(() => api(`/sessions/${sid}/messages`, "POST", { text: body }));
    if (ok) {
      setText("");
      stick.current = true;
      if (!wasAlive) live.reconnect(); // the prompt resumed the session
    }
  }

  if (error) return <p className="text-sm text-destructive">{error}</p>;
  if (!detail) return <p className="text-sm text-muted-foreground">Loading…</p>;

  const st = live.state;
  const canOperate = detail.can_operate;
  const userName = (id: number) => members.find((m) => m.user_id === id)?.username ?? (id === me.id ? me.username : undefined);
  const status = !st ? "connecting" : st.busy ? "working" : st.alive ? "ready" : "stopped";

  return (
    <div className="mx-auto flex w-full max-w-3xl flex-col gap-4 pb-40">
      <header className="space-y-1">
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
          <Link href={`/w/${detail.workspace}`} className="hover:underline">
            {detail.workspace}
          </Link>
          <span>·</span>
          <span className="font-mono">{detail.cwd}</span>
          {detail.git_branch && detail.git_branch !== "HEAD" && <Badge variant="outline">{detail.git_branch}</Badge>}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h1 className="text-lg font-semibold tracking-tight">{detail.title || "New session"}</h1>
          <div className="flex items-center gap-2">
            <Badge variant={status === "working" ? "default" : "outline"}>{status}</Badge>
            {canOperate && st?.busy && (
              <Button size="sm" variant="outline" disabled={busy} onClick={() => run(() => api(`/sessions/${sid}/interrupt`, "POST"))}>
                <Square className="size-3.5" /> Interrupt
              </Button>
            )}
            {canOperate && st && !st.alive && (me.terminal === "editors" || (me.terminal === "admins" && me.is_admin)) && (
              <Button
                size="sm"
                variant="ghost"
                title="Continue this conversation in Claude's own interface, in a web terminal."
                render={<Link href={`/w/${detail.workspace}/p/${detail.project_id}?tab=terminal&resume=${sid}`} />}
              >
                <SquareTerminal className="size-3.5" /> Terminal
              </Button>
            )}
            {canOperate && st?.alive && (
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                title="End the Claude process. The conversation stays and can be continued."
                onClick={() => run(() => api(`/sessions/${sid}/stop`, "POST"), "Session stopped")}
              >
                <CircleStop className="size-3.5" /> Stop
              </Button>
            )}
          </div>
        </div>
        <p className="text-xs text-muted-foreground">
          {[
            st?.model ?? detail.model,
            st?.permission_mode ?? detail.permission_mode,
            detail.started_by ? `started by ${detail.started_by}` : detail.origin === "cli" ? "started outside Codeport" : null,
            detail.cost_usd != null ? usd(detail.cost_usd) : null,
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
      </header>

      {conv.start > 0 && (
        <Button variant="ghost" size="sm" className="self-center" disabled={busy} onClick={loadEarlier}>
          Load earlier messages
        </Button>
      )}

      <ConversationView
        entries={conv.entries}
        sentBy={conv.sentBy}
        pending={conv.pending}
        draft={conv.draft}
        busy={!!st?.busy}
        userName={userName}
      />

      {st?.pending_permissions.map((p) => (
        <PermissionCard key={p.request_id} sessionId={sid} req={p} canAnswer={canOperate} />
      ))}
      <div ref={bottom} />

      <div className="fixed inset-x-0 bottom-0 border-t bg-background/95 backdrop-blur md:left-60">
        <div className="mx-auto max-w-3xl p-3">
          {canOperate ? (
            <form
              className="flex items-end gap-2"
              onSubmit={(e) => {
                e.preventDefault();
                void send();
              }}
            >
              <Textarea
                value={text}
                onChange={(e) => setText(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                    e.preventDefault();
                    void send();
                  }
                }}
                rows={2}
                className="max-h-60 min-h-[2.75rem] flex-1 resize-y"
                placeholder={
                  st?.busy
                    ? "Claude is working. Messages you send now are queued."
                    : st?.alive === false
                      ? "Send a message to continue this session."
                      : "Message Claude (Enter to send, Shift+Enter for a new line)"
                }
              />
              <Button type="submit" size="icon" disabled={busy || !text.trim()} aria-label="Send">
                <Send className="size-4" />
              </Button>
            </form>
          ) : (
            <p className="text-center text-xs text-muted-foreground">You can follow this session. Editors can send messages.</p>
          )}
          {!live.connected && st?.alive && <p className="mt-1 text-center text-xs text-muted-foreground">Reconnecting…</p>}
        </div>
      </div>
    </div>
  );
}
