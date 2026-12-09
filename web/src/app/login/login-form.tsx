"use client";

import { useRouter, useSearchParams } from "next/navigation";
import { useState } from "react";
import { api, ApiError, errorMessage } from "@/lib/api";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Alert, AlertDescription } from "@/components/ui/alert";
import { Field } from "@/components/app/form";

/** Only same-site relative paths, never `//host` or absolute URLs. */
function safeNext(raw: string | null): string {
  return raw && raw.startsWith("/") && !raw.startsWith("//") && !raw.startsWith("/\\") ? raw : "/";
}

export function LoginForm() {
  const router = useRouter();
  const next = safeNext(useSearchParams().get("next"));
  const [step, setStep] = useState<"password" | "code">("password");
  const [useRecovery, setUseRecovery] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  async function submit(e: React.FormEvent<HTMLFormElement>) {
    e.preventDefault();
    const form = new FormData(e.currentTarget);
    setBusy(true);
    setError(null);
    try {
      if (step === "password") {
        const r = await api<{ status: string }>("/auth/login", "POST", {
          username: form.get("username"),
          password: form.get("password"),
        });
        if (r.status === "mfa_required") {
          setStep("code");
          return;
        }
      } else {
        const value = String(form.get("code") ?? "");
        await api("/auth/2fa", "POST", useRecovery ? { recovery_code: value } : { code: value });
      }
      router.replace(next);
    } catch (err) {
      // A pending 2FA session that expired or was locked: start over.
      if (step === "code" && err instanceof ApiError && err.status === 401 && err.code !== "invalid_code") {
        setStep("password");
      }
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <Card>
      <CardContent>
        <form onSubmit={submit} className="grid gap-4">
          {error && (
            <Alert variant="destructive">
              <AlertDescription>{error}</AlertDescription>
            </Alert>
          )}
          {step === "password" ? (
            <>
              <Field id="username" name="username" label="Username" autoComplete="username" autoCapitalize="none" required autoFocus />
              <Field id="password" name="password" label="Password" type="password" autoComplete="current-password" required />
            </>
          ) : (
            <>
              <Field
                key={useRecovery ? "rc" : "totp"}
                id="code"
                name="code"
                label={useRecovery ? "Recovery code" : "Authentication code"}
                hint={useRecovery ? "One of the codes you saved when you set up 2FA." : "The 6-digit code from your authenticator app."}
                autoComplete="one-time-code"
                inputMode={useRecovery ? "text" : "numeric"}
                required
                autoFocus
              />
              <button
                type="button"
                className="justify-self-start text-xs text-muted-foreground underline-offset-4 hover:underline"
                onClick={() => setUseRecovery(!useRecovery)}
              >
                {useRecovery ? "Use an authenticator code" : "Use a recovery code"}
              </button>
            </>
          )}
          <Button type="submit" disabled={busy}>
            {busy ? "Signing in…" : step === "password" ? "Sign in" : "Verify"}
          </Button>
        </form>
      </CardContent>
    </Card>
  );
}
