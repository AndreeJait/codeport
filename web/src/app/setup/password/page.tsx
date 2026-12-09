"use client";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { PasswordForm } from "@/components/app/account";
import { useSession } from "@/components/app/session";

export default function SetupPasswordPage() {
  const { refresh, logout } = useSession();
  return (
    <Card>
      <CardHeader>
        <CardTitle>Choose a new password</CardTitle>
        <CardDescription>Your password was set by an administrator. Choose your own to continue.</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-4">
        <PasswordForm onDone={refresh} />
        <button type="button" onClick={logout} className="justify-self-start text-xs text-muted-foreground hover:underline">
          Sign out
        </button>
      </CardContent>
    </Card>
  );
}
