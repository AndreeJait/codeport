import "server-only";

/**
 * Base URL of the Codeport daemon, read at request time so one image works in
 * every environment. Only reachable on the internal Docker network.
 */
export function daemonUrl(): URL {
  return new URL(process.env.CODEPORT_DAEMON_URL ?? "http://daemon:8787");
}

export type DaemonHealth =
  | { ok: true; version: string }
  | { ok: false; error: string };

/** Ask the daemon for its health. Never throws. */
export async function getDaemonHealth(timeoutMs = 2000): Promise<DaemonHealth> {
  try {
    const res = await fetch(new URL("/healthz", daemonUrl()), {
      cache: "no-store",
      signal: AbortSignal.timeout(timeoutMs),
    });
    if (!res.ok) return { ok: false, error: `HTTP ${res.status}` };
    const body = (await res.json()) as { status?: string; version?: string };
    return body.status === "ok"
      ? { ok: true, version: body.version ?? "unknown" }
      : { ok: false, error: "unexpected response" };
  } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : String(err) };
  }
}
