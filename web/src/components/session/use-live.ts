"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import type { LiveEvent, LiveState } from "@/lib/types";

/**
 * Subscribe to a session's Server-Sent Events. The browser reconnects by
 * itself (sending Last-Event-ID); events already applied are skipped by their
 * `<generation>:<seq>` id, and a `reset` asks the caller to reload history.
 */
export function useLiveSession(
  sessionId: string,
  onEvent: (e: LiveEvent) => void,
  onReset: () => void,
) {
  const [state, setState] = useState<LiveState | null>(null);
  const [connected, setConnected] = useState(false);
  const [nonce, setNonce] = useState(0);
  const seen = useRef({ gen: "", seq: -1 });
  const handlers = useRef({ onEvent, onReset });
  useEffect(() => {
    handlers.current = { onEvent, onReset };
  });

  useEffect(() => {
    const es = new EventSource(`/api/sessions/${encodeURIComponent(sessionId)}/events`);
    const split = (id: string) => {
      const i = id.lastIndexOf(":");
      return i < 0 ? null : { gen: id.slice(0, i), seq: Number(id.slice(i + 1)) };
    };
    es.addEventListener("state", (m) => {
      setConnected(true);
      setState(JSON.parse(m.data) as LiveState);
      const id = split(m.lastEventId);
      // A new process numbers its events from zero again.
      if (id && id.gen !== seen.current.gen) seen.current = { gen: id.gen, seq: -1 };
    });
    es.addEventListener("live", (m) => {
      const id = split(m.lastEventId);
      if (id) {
        if (id.gen === seen.current.gen && id.seq <= seen.current.seq) return;
        seen.current = id;
      }
      const ev = JSON.parse(m.data) as LiveEvent;
      if (ev.kind === "state") setState(ev.state);
      handlers.current.onEvent(ev);
    });
    es.addEventListener("reset", () => handlers.current.onReset());
    es.onerror = () => setConnected(false);
    return () => es.close();
  }, [sessionId, nonce]);

  const reconnect = useCallback(() => setNonce((n) => n + 1), []);
  return { state, connected, reconnect };
}
