"use client";

import { useRouter } from "next/navigation";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { toast } from "sonner";
import { api } from "@/lib/api";
import { pushActiveFor } from "@/lib/push";
import type { Task } from "@/lib/types";

const EVERY_MS = 20_000;

function permissionNow(): NotificationPermission | "unsupported" {
  return typeof Notification === "undefined" ? "unsupported" : Notification.permission;
}

/** Browser notification permission, and a way to ask for it. */
export function useNotifications() {
  const [, bump] = useState(0);
  const permission = useSyncExternalStore(
    () => () => {},
    permissionNow,
    () => "unsupported" as const,
  );
  async function enable() {
    if (typeof Notification === "undefined") return;
    await Notification.requestPermission();
    bump((n) => n + 1);
  }
  return { permission, enable };
}

function message(t: Task): string {
  const what = t.status === "succeeded" ? "finished" : t.status === "cancelled" ? "was cancelled" : "failed";
  return `Task #${t.id} ${what}: ${t.title}`;
}

/**
 * Polls for the signed-in user's tasks that finished since the last check and
 * shows them (in-app toast, plus a browser notification when allowed). The
 * last check is remembered per user, so finishing while the app was closed
 * still shows up on the next visit.
 */
export function TaskNotifier({ userId }: { userId: number }) {
  const router = useRouter();
  const since = useRef<number | null>(null);
  const key = `codeport.tasks.since.${userId}`;

  useEffect(() => {
    let stopped = false;
    async function check() {
      if (stopped || document.visibilityState !== "visible") return;
      if (since.current === null) {
        const stored = Number(localStorage.getItem(key));
        if (stored > 0) since.current = stored;
        else {
          // First visit: start from the server's clock, without old news.
          const r = await api<{ now: number }>(`/me/tasks/finished?since=${2 ** 31}`).catch(() => null);
          if (!r) return;
          since.current = r.now;
          localStorage.setItem(key, String(r.now));
          return;
        }
      }
      const r = await api<{ tasks: Task[]; now: number }>(`/me/tasks/finished?since=${since.current}`).catch(() => null);
      if (!r || stopped) return;
      const last = r.tasks.reduce((m, t) => Math.max(m, t.finished_at ?? 0), since.current);
      since.current = last;
      localStorage.setItem(key, String(last));
      for (const t of r.tasks) {
        const href = t.session_id ? `/s/${t.session_id}` : "/";
        const text = message(t);
        const show = t.status === "succeeded" ? toast.success : t.status === "failed" ? toast.error : toast.info;
        show(text, { action: { label: "Open", onClick: () => router.push(href) }, duration: 15_000 });
        // With push on, the service worker already shows a system notification.
        if (typeof Notification !== "undefined" && Notification.permission === "granted" && !pushActiveFor(userId)) {
          const n = new Notification("Codeport", { body: text, tag: `task-${t.id}` });
          n.onclick = () => {
            window.focus();
            router.push(href);
          };
        }
      }
    }
    void check();
    const id = setInterval(() => void check(), EVERY_MS);
    const onVisible = () => void check();
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      stopped = true;
      clearInterval(id);
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [key, router, userId]);

  return null;
}
