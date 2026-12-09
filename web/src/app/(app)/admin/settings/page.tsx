"use client";

import { useEffect, useState } from "react";
import { api } from "@/lib/api";
import type { AdminSettings } from "@/lib/types";
import { PageHeader, useAction } from "@/components/app/form";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Switch } from "@/components/ui/switch";

export default function AdminSettingsPage() {
  const [s, setS] = useState<AdminSettings | null>(null);
  const { busy, run } = useAction();
  useEffect(() => {
    api<AdminSettings>("/admin/settings").then(setS).catch(() => undefined);
  }, []);
  if (!s) return <p className="text-sm text-muted-foreground">Loading…</p>;
  const forced = s.access_mode === "public";
  return (
    <>
      <PageHeader title="Settings" description="Instance-wide security settings." />
      <Card>
        <CardHeader>
          <CardTitle>Access</CardTitle>
          <CardDescription>Set by environment variables on the server (see .env.example).</CardDescription>
        </CardHeader>
        <CardContent className="grid gap-1 text-sm">
          <div>
            Access mode: <span className="font-mono">{s.access_mode}</span>
          </div>
          <div>
            Public URL: <span className="font-mono">{s.public_url ?? "—"}</span>
          </div>
          <div>Cloudflare Access verification: {s.cf_access ? "on" : "off"}</div>
        </CardContent>
      </Card>
      <Card>
        <CardHeader>
          <CardTitle>Two-factor authentication</CardTitle>
          <CardDescription>
            {forced
              ? "Always required for everyone in public mode."
              : "Require every user to set up 2FA. Admins always need it in private mode."}
          </CardDescription>
        </CardHeader>
        <CardContent>
          <label className="flex items-center gap-2 text-sm">
            <Switch
              checked={forced || s.require_2fa}
              disabled={forced || busy}
              onCheckedChange={(require_2fa) =>
                run(async () => setS(await api<AdminSettings>("/admin/settings", "PUT", { require_2fa })), "Saved")
              }
            />
            Require 2FA for all users
          </label>
        </CardContent>
      </Card>
    </>
  );
}
