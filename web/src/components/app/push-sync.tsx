"use client";

import { useEffect } from "react";
import { captureInstallPrompt, syncPush } from "@/lib/push";

/** Keeps this browser's push subscription in step with the signed-in user. */
export function PushSync({ userId }: { userId: number }) {
  useEffect(() => {
    captureInstallPrompt();
    void syncPush(userId).catch(() => undefined);
  }, [userId]);
  return null;
}
