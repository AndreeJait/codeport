"use client";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { TwoFactorSetup } from "@/components/app/account";
import { useSession } from "@/components/app/session";

export default function SetupTwoFactorPage() {
  const { refresh, logout } = useSession();
  return (
    <Card>
      <CardHeader>
        <CardTitle>Set up two-factor authentication</CardTitle>
        <CardDescription>This instance requires a second factor for your account.</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <TwoFactorSetup onDone={refresh} />
        <button type="button" onClick={logout} className="justify-self-start text-xs text-muted-foreground hover:underline">
          Sign out
        </button>
      </CardContent>
    </Card>
  );
}
