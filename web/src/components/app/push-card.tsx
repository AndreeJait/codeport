"use client";

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { api, formatTime } from "@/lib/api";
import {
  canInstall,
  currentSubscription,
  disablePush,
  enablePush,
  isIOS,
  isStandalone,
  promptInstall,
  pushActiveFor,
  pushSupported,
  subscribeInstall,
} from "@/lib/push";
import type { PushInfo, PushPrefs } from "@/lib/types";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";
import { useAction } from "./form";
import { useSession } from "./session";

const PREFS: { key: keyof PushPrefs; label: string; hint: string }[] = [
  { key: "tasks", label: "Tasks", hint: "A background task you queued finished, failed or was cancelled." },
  { key: "permissions", label: "Permission prompts", hint: "Claude is waiting for you to allow or deny something." },
  { key: "replies", label: "Long replies", hint: "Claude finished a reply that took a while." },
];

type DeviceState = "unsupported" | "needs-install" | "blocked" | "on" | "off";

async function readState(userId: number | undefined): Promise<{ info: PushInfo | null; device: DeviceState }> {
  const info = await api<PushInfo>("/me/push").catch(() => null);
  let device: DeviceState;
  if (!pushSupported()) {
    device = isIOS() && !isStandalone() ? "needs-install" : "unsupported";
  } else if (Notification.permission === "denied") {
    device = "blocked";
  } else {
    const sub = await currentSubscription().catch(() => null);
    device = sub && userId !== undefined && pushActiveFor(userId) ? "on" : "off";
  }
  return { info, device };
}

/** Push notifications: this device, what to send, and every subscribed device. */
export function PushCard() {
  const { me } = useSession();
  const [info, setInfo] = useState<PushInfo | null>(null);
  const [device, setDevice] = useState<DeviceState>("off");
  const { busy, run } = useAction();
  const installable = useSyncExternalStore(subscribeInstall, canInstall, () => false);

  const userId = me?.id;
  const load = useCallback(
    () =>
      readState(userId).then(({ info, device }) => {
        setInfo(info);
        setDevice(device);
      }),
    [userId],
  );

  useEffect(() => {
    let live = true;
    readState(userId).then((r) => {
      if (!live) return;
      setInfo(r.info);
      setDevice(r.device);
    });
    return () => {
      live = false;
    };
  }, [userId]);

  if (!me || !info) return null;

  async function setPref(key: keyof PushPrefs, value: boolean) {
    if (!info) return;
    const prefs = { ...info.prefs, [key]: value };
    setInfo({ ...info, prefs });
    await run(() => api("/me/push/prefs", "PUT", prefs));
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle>Notifications</CardTitle>
        <CardDescription>
          Get a notification on your phone or computer when Codeport needs you, even with no tab open. Notifications show
          the event and the project, never your prompts, commands or code.
        </CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        {!info.available ? (
          <Alert>
            <AlertDescription>Push notifications are turned off on this server (CODEPORT_PUSH=off).</AlertDescription>
          </Alert>
        ) : (
          <div className="grid gap-3">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-medium">This device</span>
              {device === "on" && <Badge>On</Badge>}
              {device === "off" && <Badge variant="outline">Off</Badge>}
              {device === "blocked" && <Badge variant="destructive">Blocked</Badge>}
            </div>
            {device === "needs-install" && (
              <p className="text-sm text-muted-foreground">
                On iPhone and iPad, notifications work in the installed app: tap the Share button, choose{" "}
                <strong>Add to Home Screen</strong>, then open Codeport from your home screen and turn notifications on there.
              </p>
            )}
            {device === "unsupported" && (
              <p className="text-sm text-muted-foreground">This browser cannot receive push notifications.</p>
            )}
            {device === "blocked" && (
              <p className="text-sm text-muted-foreground">
                Notifications are blocked for this site. Allow them in the browser&apos;s site settings, then reload.
              </p>
            )}
            <div className="flex flex-wrap gap-2">
              {device === "off" && (
                <Button
                  disabled={busy}
                  onClick={() => run(async () => { await enablePush(info.public_key!, me.id); await load(); }, "Notifications are on for this device")}
                >
                  Turn on for this device
                </Button>
              )}
              {device === "on" && (
                <>
                  <Button
                    variant="outline"
                    disabled={busy}
                    onClick={() =>
                      run(async () => {
                        const r = await api<{ sent: number; failed: number }>("/me/push/test", "POST");
                        if (r.sent === 0) throw new Error("No device accepted the test. Turn notifications off and on again.");
                      }, "Test sent")
                    }
                  >
                    Send a test
                  </Button>
                  <Button variant="ghost" disabled={busy} onClick={() => run(async () => { await disablePush(); await load(); }, "Notifications are off for this device")}>
                    Turn off
                  </Button>
                </>
              )}
              {installable && !isStandalone() && (
                <Button variant="outline" onClick={() => void promptInstall()}>
                  Install app
                </Button>
              )}
            </div>
          </div>
        )}

        <div className="grid gap-3">
          <p className="text-sm font-medium">Notify me about</p>
          {PREFS.map((p) => (
            <label key={p.key} className="flex items-start gap-3">
              <Switch className="mt-0.5" checked={info.prefs[p.key]} disabled={busy} onCheckedChange={(v) => void setPref(p.key, v)} />
              <span className="grid gap-0.5">
                <span className="text-sm">{p.label}</span>
                <span className="text-xs text-muted-foreground">{p.hint}</span>
              </span>
            </label>
          ))}
        </div>

        {info.devices.length > 0 && (
          <div className="grid gap-2">
            <p className="text-sm font-medium">Devices</p>
            <ul className="divide-y rounded-md border">
              {info.devices.map((d) => (
                <li key={d.id} className="flex items-center justify-between gap-3 px-3 py-2">
                  <div className="min-w-0">
                    <div className="flex flex-wrap items-center gap-1.5 text-sm">
                      <span className="truncate">{d.label}</span>
                      {d.current && <Badge variant="outline">This device</Badge>}
                      {d.failures > 0 && <Badge variant="destructive">{d.failures} failed</Badge>}
                    </div>
                    <p className="text-xs text-muted-foreground">
                      Added {formatTime(d.created_at)} · last delivered {formatTime(d.last_ok_at)}
                    </p>
                  </div>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    onClick={() =>
                      run(async () => {
                        if (d.current) await disablePush(false);
                        await api(`/me/push/devices/${d.id}`, "DELETE");
                        await load();
                      }, "Device removed")
                    }
                  >
                    Remove
                  </Button>
                </li>
              ))}
            </ul>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
