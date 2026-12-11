"use client";

import { useEffect, useRef, useState } from "react";
import "@xterm/xterm/css/xterm.css";
import { api, errorMessage } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";

function fromBase64(s: string): Uint8Array {
  const bin = atob(s);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

/** Keys phones don't have. */
const KEYS: { label: string; data: string }[] = [
  { label: "Esc", data: "\x1b" },
  { label: "Tab", data: "\t" },
  { label: "^C", data: "\x03" },
  { label: "←", data: "\x1b[D" },
  { label: "↑", data: "\x1b[A" },
  { label: "↓", data: "\x1b[B" },
  { label: "→", data: "\x1b[C" },
];

/**
 * One server terminal. Output arrives over Server-Sent Events (replayed from
 * the server's scrollback on every (re)connect); keystrokes are batched and
 * POSTed in order.
 */
export function TerminalView({ id, onExit }: { id: string; onExit?: (code: number | null) => void }) {
  const box = useRef<HTMLDivElement>(null);
  const [status, setStatus] = useState<"connecting" | "connected" | "reconnecting" | "exited">("connecting");
  const [error, setError] = useState<string | null>(null);
  const [ctrl, setCtrl] = useState(false);
  const ctrlRef = useRef(false);
  const sendRef = useRef<(data: string) => void>(() => {});
  const focusRef = useRef<() => void>(() => {});
  const onExitRef = useRef(onExit);
  useEffect(() => {
    onExitRef.current = onExit;
  });

  useEffect(() => {
    ctrlRef.current = ctrl;
  }, [ctrl]);

  useEffect(() => {
    let disposed = false;
    let cleanup = () => {};
    (async () => {
      const [{ Terminal }, { FitAddon }] = await Promise.all([import("@xterm/xterm"), import("@xterm/addon-fit")]);
      if (disposed || !box.current) return;
      const small = window.matchMedia("(max-width: 640px)").matches;
      const term = new Terminal({
        cursorBlink: true,
        fontSize: small ? 12 : 13,
        fontFamily: "ui-monospace, SFMono-Regular, Menlo, Consolas, monospace",
        scrollback: 5000,
        theme: { background: "#0b0b0c", foreground: "#e4e4e7", cursor: "#e4e4e7" },
      });
      const fit = new FitAddon();
      term.loadAddon(fit);
      term.open(box.current);
      fit.fit();
      focusRef.current = () => term.focus();

      // Input: batched, one request at a time so keystrokes stay in order.
      let pending = "";
      let sending = false;
      let timer: ReturnType<typeof setTimeout> | null = null;
      const flush = async () => {
        if (sending || !pending) return;
        sending = true;
        const data = pending;
        pending = "";
        try {
          // The device being typed on decides the size.
          await api(`/terminals/${id}/input`, "POST", { data, cols: term.cols, rows: term.rows });
          setError(null);
        } catch (e) {
          setError(errorMessage(e));
        }
        sending = false;
        if (pending) void flush();
      };
      const send = (data: string) => {
        pending += data;
        if (timer) clearTimeout(timer);
        timer = setTimeout(() => void flush(), 12);
      };
      sendRef.current = send;
      const typed = term.onData((data) => {
        // The on-screen Ctrl key: the next letter becomes a control character.
        if (ctrlRef.current && data.length === 1 && /[a-z@[\\\]^_]/i.test(data)) {
          data = String.fromCharCode(data.toUpperCase().charCodeAt(0) & 0x1f);
          setCtrl(false);
        }
        send(data);
      });

      // Size: fit to the box (whose size doesn't depend on its content), and
      // tell the server when the box itself changed.
      let lastBox = "";
      let lastSize = "";
      const pushSize = () => {
        const el = box.current;
        if (!el) return;
        const boxSize = `${el.clientWidth}x${el.clientHeight}`;
        if (boxSize === lastBox) return;
        lastBox = boxSize;
        try {
          fit.fit();
        } catch {
          return;
        }
        const size = `${term.cols}x${term.rows}`;
        if (size === lastSize) return;
        lastSize = size;
        void api(`/terminals/${id}/resize`, "POST", { cols: term.cols, rows: term.rows }).catch(() => {});
      };
      let resizeTimer: ReturnType<typeof setTimeout> | null = null;
      const observer = new ResizeObserver(() => {
        if (resizeTimer) clearTimeout(resizeTimer);
        resizeTimer = setTimeout(pushSize, 80);
      });
      observer.observe(box.current);
      pushSize();

      // Output.
      const es = new EventSource(`/api/terminals/${encodeURIComponent(id)}/events`);
      es.onopen = () => setStatus("connected");
      es.addEventListener("reset", () => term.reset());
      es.addEventListener("out", (m) => {
        const { d } = JSON.parse(m.data) as { d: string };
        term.write(fromBase64(d));
      });
      es.addEventListener("exit", (m) => {
        const { code } = JSON.parse(m.data) as { code: number | null };
        term.write(`\r\n\x1b[2m[exited${code === null ? "" : ` with code ${code}`}]\x1b[0m\r\n`);
        es.close();
        setStatus("exited");
        onExitRef.current?.(code);
      });
      es.onerror = () => setStatus((s) => (s === "exited" ? s : "reconnecting"));
      term.focus();

      cleanup = () => {
        es.close();
        observer.disconnect();
        typed.dispose();
        if (timer) clearTimeout(timer);
        if (resizeTimer) clearTimeout(resizeTimer);
        term.dispose();
      };
    })();
    return () => {
      disposed = true;
      cleanup();
    };
  }, [id]);

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <div className="flex flex-wrap items-center gap-1 sm:hidden">
        <Button
          size="sm"
          variant={ctrl ? "default" : "outline"}
          className="h-8 px-2.5 font-mono text-xs"
          onClick={() => {
            setCtrl((c) => !c);
            focusRef.current();
          }}
        >
          Ctrl
        </Button>
        {KEYS.map((k) => (
          <Button
            key={k.label}
            size="sm"
            variant="outline"
            className="h-8 px-2.5 font-mono text-xs"
            onClick={() => {
              sendRef.current(k.data);
              focusRef.current();
            }}
          >
            {k.label}
          </Button>
        ))}
      </div>
      <div className={cn("relative h-[max(18rem,calc(100dvh-19rem))] rounded-lg bg-[#0b0b0c]", status === "exited" && "opacity-80")}>
        <div ref={box} className="absolute inset-2 overflow-hidden" />
      </div>
      <p className="text-xs text-muted-foreground">
        {status === "connecting"
          ? "Connecting…"
          : status === "reconnecting"
            ? "Reconnecting…"
            : status === "exited"
              ? "The program exited."
              : "Connected. It keeps running when you leave this page."}
        {error && <span className="ml-2 text-destructive">{error}</span>}
      </p>
    </div>
  );
}
