import type { MetadataRoute } from "next";

/** Lets phones and desktops install Codeport as an app (needed for push on iOS). */
export default function manifest(): MetadataRoute.Manifest {
  return {
    name: "Codeport",
    short_name: "Codeport",
    description: "Self-hosted control panel for Claude Code",
    start_url: "/",
    scope: "/",
    display: "standalone",
    background_color: "#ffffff",
    theme_color: "#171717",
    icons: [
      { src: "/icons/icon-192.png", sizes: "192x192", type: "image/png" },
      { src: "/icons/icon-512.png", sizes: "512x512", type: "image/png" },
      { src: "/icons/maskable-512.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
    ],
  };
}
