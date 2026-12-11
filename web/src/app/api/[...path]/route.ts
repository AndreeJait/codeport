import type { NextRequest } from "next/server";
import { daemonUrl } from "@/lib/daemon";

/**
 * Forwards /api/* to the daemon. The web app holds no business logic; the
 * daemon authenticates and authorizes every request.
 *
 * - The upstream host always comes from config, never from the request.
 * - Only an allowlist of headers is forwarded in each direction.
 * - Responses stream through, so Server-Sent Events (/api/sessions/:id/events)
 *   work; the upstream request is aborted when the browser disconnects.
 */

const FORWARD_REQUEST_HEADERS = [
  "accept",
  "accept-language",
  // Cloudflare Access JWT; verified by the daemon when CF_ACCESS_AUD is set.
  "cf-access-jwt-assertion",
  "content-type",
  "cookie",
  // SSE reconnects resume from the last event the browser saw.
  "last-event-id",
  "origin",
  "sec-fetch-site",
  "user-agent",
];

const FORWARD_RESPONSE_HEADERS = [
  "cache-control",
  "content-disposition",
  "content-type",
  "etag",
  "last-modified",
  "location",
  "retry-after",
  "set-cookie",
  "x-accel-buffering",
];

async function forward(req: NextRequest, ctx: RouteContext<"/api/[...path]">): Promise<Response> {
  const { path } = await ctx.params;
  const target = new URL(`/api/${path.map(encodeURIComponent).join("/")}`, daemonUrl());
  target.search = req.nextUrl.search;

  const headers = new Headers();
  for (const name of FORWARD_REQUEST_HEADERS) {
    const value = req.headers.get(name);
    if (value !== null) headers.set(name, value);
  }
  // Webhook calls authenticate with a bearer token; no other route takes one.
  if (path[0] === "hooks") {
    const auth = req.headers.get("authorization");
    if (auth !== null) headers.set("authorization", auth);
  }
  // Client IP for rate limiting; the daemon decides which proxy headers to trust.
  for (const name of ["cf-connecting-ip", "x-forwarded-for"]) {
    const value = req.headers.get(name);
    if (value !== null) headers.set(name, value);
  }
  headers.set("x-forwarded-host", req.headers.get("host") ?? "");
  headers.set("x-forwarded-proto", req.nextUrl.protocol.replace(":", ""));

  const hasBody = req.method !== "GET" && req.method !== "HEAD";
  let upstream: Response;
  try {
    upstream = await fetch(target, {
      method: req.method,
      headers,
      body: hasBody ? req.body : undefined,
      // Required by Node's fetch when streaming a request body.
      ...(hasBody ? { duplex: "half" } : {}),
      redirect: "manual",
      cache: "no-store",
      signal: req.signal,
    } as RequestInit);
  } catch {
    return Response.json({ error: "daemon_unavailable" }, { status: 502 });
  }

  const out = new Headers();
  for (const name of FORWARD_RESPONSE_HEADERS) {
    if (name === "set-cookie") {
      for (const cookie of upstream.headers.getSetCookie()) out.append("set-cookie", cookie);
    } else {
      const value = upstream.headers.get(name);
      if (value !== null) out.set(name, value);
    }
  }
  return new Response(upstream.body, { status: upstream.status, headers: out });
}

export const GET = forward;
export const POST = forward;
export const PUT = forward;
export const PATCH = forward;
export const DELETE = forward;
