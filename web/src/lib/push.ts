/**
 * Browser side of push notifications: the service worker, this device's
 * subscription, and which user turned it on. The daemon holds the keys and
 * sends; see daemon/crates/api/src/push.rs.
 */

import { api } from "@/lib/api";
import type { PushInfo } from "@/lib/types";

/** Which user turned push on in this browser (see `syncPush`). */
const OWNER_KEY = "codeport.push.user";

export function pushSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    "serviceWorker" in navigator &&
    "PushManager" in window &&
    "Notification" in window
  );
}

/** iPhone / iPad (iPadOS reports itself as a Mac with touch). */
export function isIOS(): boolean {
  if (typeof navigator === "undefined") return false;
  return /iPad|iPhone|iPod/.test(navigator.userAgent) || (navigator.userAgent.includes("Mac") && navigator.maxTouchPoints > 1);
}

/** Running as an installed app (home screen / desktop app window). */
export function isStandalone(): boolean {
  if (typeof window === "undefined") return false;
  return window.matchMedia("(display-mode: standalone)").matches || (navigator as { standalone?: boolean }).standalone === true;
}

/** A short name for this device, e.g. "Chrome on Android". */
export function deviceLabel(): string {
  const ua = navigator.userAgent;
  const browser = /Edg\//.test(ua)
    ? "Edge"
    : /Firefox\//.test(ua)
      ? "Firefox"
      : /OPR\//.test(ua)
        ? "Opera"
        : /Chrome\//.test(ua)
          ? "Chrome"
          : /Safari\//.test(ua)
            ? "Safari"
            : "Browser";
  const os = /Android/.test(ua)
    ? "Android"
    : /iPhone|iPod/.test(ua)
      ? "iPhone"
      : /iPad/.test(ua) || (ua.includes("Mac") && navigator.maxTouchPoints > 1)
        ? "iPad"
        : /Windows/.test(ua)
          ? "Windows"
          : /Mac OS X/.test(ua)
            ? "macOS"
            : /Linux/.test(ua)
              ? "Linux"
              : "";
  const app = isStandalone() ? " (app)" : "";
  return os ? `${browser} on ${os}${app}` : `${browser}${app}`;
}

function keyBytes(base64url: string): Uint8Array<ArrayBuffer> {
  const pad = "=".repeat((4 - (base64url.length % 4)) % 4);
  const raw = atob((base64url + pad).replace(/-/g, "+").replace(/_/g, "/"));
  const out = new Uint8Array(new ArrayBuffer(raw.length));
  for (let i = 0; i < raw.length; i++) out[i] = raw.charCodeAt(i);
  return out;
}

function sameKey(sub: PushSubscription, publicKey: string): boolean {
  const have = sub.options.applicationServerKey;
  if (!have) return false;
  const a = new Uint8Array(have);
  const b = keyBytes(publicKey);
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

async function registration(): Promise<ServiceWorkerRegistration> {
  await navigator.serviceWorker.register("/sw.js", { scope: "/", updateViaCache: "none" });
  return navigator.serviceWorker.ready;
}

/** This browser's current subscription, if any (without registering a worker). */
export async function currentSubscription(): Promise<PushSubscription | null> {
  if (!pushSupported()) return null;
  const reg = await navigator.serviceWorker.getRegistration("/");
  return (await reg?.pushManager.getSubscription()) ?? null;
}

async function send(sub: PushSubscription): Promise<void> {
  await api("/me/push/subscribe", "POST", { ...sub.toJSON(), label: deviceLabel() });
}

/** Ask for permission, subscribe this browser and register it for `userId`. */
export async function enablePush(publicKey: string, userId: number): Promise<void> {
  const permission = await Notification.requestPermission();
  if (permission !== "granted") {
    throw new Error(
      permission === "denied"
        ? "Notifications are blocked for this site. Allow them in the browser's site settings."
        : "Notifications were not allowed.",
    );
  }
  const reg = await registration();
  let sub = await reg.pushManager.getSubscription();
  if (sub && !sameKey(sub, publicKey)) {
    await sub.unsubscribe();
    sub = null;
  }
  sub ??= await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: keyBytes(publicKey) });
  await send(sub);
  localStorage.setItem(OWNER_KEY, String(userId));
}

/** Turn push off for this browser. `tellServer: false` when signing out (the server drops it then). */
export async function disablePush(tellServer = true): Promise<void> {
  localStorage.removeItem(OWNER_KEY);
  const sub = await currentSubscription().catch(() => null);
  if (!sub) return;
  if (tellServer) await api("/me/push/unsubscribe", "POST", { endpoint: sub.endpoint }).catch(() => undefined);
  await sub.unsubscribe().catch(() => undefined);
}

/** Whether this browser receives push for this user (so in-tab notifications can stay quiet). */
export function pushActiveFor(userId: number): boolean {
  return (
    pushSupported() &&
    Notification.permission === "granted" &&
    typeof localStorage !== "undefined" &&
    localStorage.getItem(OWNER_KEY) === String(userId)
  );
}

/**
 * On app start: keep this browser's subscription in step with the server.
 * - Turned on by this user: re-register it (new sign-in session, or the server
 *   created a new key and every device must subscribe again).
 * - Turned on by someone else who signed in here before: remove it, so this
 *   user never receives (or hands over) another account's notifications.
 */
export async function syncPush(userId: number): Promise<void> {
  if (!pushSupported()) return;
  const owner = localStorage.getItem(OWNER_KEY);
  const sub = await currentSubscription().catch(() => null);
  if (!owner) {
    if (sub) await sub.unsubscribe().catch(() => undefined);
    return;
  }
  if (owner !== String(userId)) {
    await disablePush(false);
    return;
  }
  if (Notification.permission !== "granted") return;
  const info = await api<PushInfo>("/me/push").catch(() => null);
  if (!info?.available || !info.public_key) return;
  if (sub && sameKey(sub, info.public_key)) {
    // Known for this sign-in already: nothing to do.
    if (!info.devices.some((d) => d.current)) await send(sub).catch(() => undefined);
  } else {
    await enablePush(info.public_key, userId).catch(() => undefined);
  }
}

/* ---- "Install app" prompt (Chromium browsers) ---- */

type InstallEvent = Event & { prompt: () => Promise<void> };
let installEvent: InstallEvent | null = null;
const installListeners = new Set<() => void>();
let capturing = false;

/** Keep the browser's install offer so a button can show it later. */
export function captureInstallPrompt(): void {
  if (capturing || typeof window === "undefined") return;
  capturing = true;
  const changed = () => installListeners.forEach((f) => f());
  window.addEventListener("beforeinstallprompt", (e) => {
    e.preventDefault();
    installEvent = e as InstallEvent;
    changed();
  });
  window.addEventListener("appinstalled", () => {
    installEvent = null;
    changed();
  });
}

export function subscribeInstall(f: () => void): () => void {
  installListeners.add(f);
  return () => installListeners.delete(f);
}

export function canInstall(): boolean {
  return installEvent !== null;
}

export async function promptInstall(): Promise<void> {
  const e = installEvent;
  installEvent = null;
  installListeners.forEach((f) => f());
  await e?.prompt();
}
