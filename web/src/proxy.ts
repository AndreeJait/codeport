import { NextResponse, type NextRequest } from "next/server";

/**
 * Security headers for every page (DESIGN §3.3). API responses also get the
 * daemon's own headers.
 *
 * Scripts: pages are prerendered (no per-request nonce is possible), so inline
 * scripts are allowed but only from this origin; no third-party sources at all.
 * HSTS is sent in public mode, where the site is only served over HTTPS.
 */
export function proxy(request: NextRequest) {
  const dev = process.env.NODE_ENV === "development";
  const csp = [
    "default-src 'self'",
    `script-src 'self' 'unsafe-inline'${dev ? " 'unsafe-eval'" : ""}`,
    "style-src 'self' 'unsafe-inline'",
    "img-src 'self' data: blob:",
    "font-src 'self'",
    `connect-src 'self'${dev ? " ws: wss:" : ""}`,
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    "frame-ancestors 'none'",
  ].join("; ");

  const res = NextResponse.next();
  const h = res.headers;
  h.set("Content-Security-Policy", csp);
  h.set("X-Frame-Options", "DENY");
  h.set("X-Content-Type-Options", "nosniff");
  h.set("Referrer-Policy", "same-origin");
  h.set("Permissions-Policy", "camera=(), microphone=(), geolocation=(), payment=()");
  h.set("Cross-Origin-Opener-Policy", "same-origin");
  if (process.env.ACCESS_MODE === "public") {
    h.set("Strict-Transport-Security", "max-age=31536000; includeSubDomains");
  }
  // Signed-in pages must not be stored by shared caches.
  if (!request.nextUrl.pathname.startsWith("/_next/")) h.set("Cache-Control", "private, no-store");
  return res;
}

export const config = {
  matcher: ["/((?!_next/static|_next/image|favicon.ico).*)"],
};
