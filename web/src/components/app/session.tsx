"use client";

import { usePathname, useRouter } from "next/navigation";
import { createContext, useCallback, useContext, useEffect, useState } from "react";
import { api, ApiError } from "@/lib/api";
import { disablePush } from "@/lib/push";
import type { Me } from "@/lib/types";

interface SessionValue {
  me: Me;
  refresh: () => Promise<void>;
  logout: () => Promise<void>;
}

const SessionContext = createContext<SessionValue | null>(null);

export function useSession(): SessionValue {
  const v = useContext(SessionContext);
  if (!v) throw new Error("useSession outside SessionProvider");
  return v;
}

/** Where an account with open requirements must go first. */
function requiredPath(me: Me): string | null {
  if (me.must_change_password) return "/setup/password";
  if (me.two_factor_required && !me.totp_enabled) return "/setup/2fa";
  return null;
}

/**
 * Loads the signed-in user and enforces the account flow on the client:
 * signed out → /login, password change → /setup/password, 2FA → /setup/2fa.
 * The daemon enforces the same rules on every API call; this only routes.
 */
export function SessionProvider({ children, setup = false }: { children: React.ReactNode; setup?: boolean }) {
  const router = useRouter();
  const pathname = usePathname();
  const [me, setMe] = useState<Me | null>(null);

  const refresh = useCallback(
    () =>
      api<Me>("/me").then(setMe, (e) => {
        if (e instanceof ApiError && e.status === 401) {
          router.replace(`/login?next=${encodeURIComponent(pathname)}`);
        } else {
          throw e;
        }
      }),
    [router, pathname],
  );

  const logout = useCallback(async () => {
    // Stop this browser's notifications; the server drops the subscription with the session.
    await disablePush(false).catch(() => undefined);
    await api("/auth/logout", "POST").catch(() => undefined);
    router.replace("/login");
  }, [router]);

  useEffect(() => {
    // Load once on mount; errors other than 401 surface in the console.
    refresh().catch(console.error);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const target = me ? requiredPath(me) : null;
  useEffect(() => {
    if (!me) return;
    if (target && target !== pathname) router.replace(target);
    else if (!target && setup) router.replace("/");
  }, [me, target, pathname, setup, router]);

  const ready = me && (setup ? target === pathname : target === null);
  if (!ready) {
    return (
      <div className="flex min-h-svh items-center justify-center text-sm text-muted-foreground">Loading…</div>
    );
  }
  return <SessionContext.Provider value={{ me, refresh, logout }}>{children}</SessionContext.Provider>;
}
