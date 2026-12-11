"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { cn } from "@/lib/utils";

/** Tabs across a workspace's pages. */
export function WorkspaceNav({ slug, canManage }: { slug: string; canManage: boolean }) {
  const pathname = usePathname();
  const base = `/w/${slug}`;
  const tabs = [
    { href: base, label: "Overview", exact: true },
    { href: `${base}/tasks`, label: "Tasks" },
    { href: `${base}/automation`, label: "Automation" },
    { href: `${base}/usage`, label: "Usage" },
    ...(canManage ? [{ href: `${base}/settings`, label: "Settings" }] : []),
  ];
  return (
    <nav className="-mt-2 flex gap-1 overflow-x-auto border-b text-sm">
      {tabs.map((t) => {
        const active = t.exact ? pathname === t.href || pathname.startsWith(`${base}/p/`) : pathname.startsWith(t.href);
        return (
          <Link
            key={t.href}
            href={t.href}
            className={cn(
              "-mb-px border-b-2 border-transparent px-3 py-2 whitespace-nowrap text-muted-foreground hover:text-foreground",
              active && "border-foreground font-medium text-foreground",
            )}
          >
            {t.label}
          </Link>
        );
      })}
    </nav>
  );
}
