"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";
import { useState } from "react";
import { BarChart3, Boxes, FolderTree, LayoutDashboard, LogOut, Menu, ScrollText, Settings, ShieldCheck, UserRound, Users, X } from "lucide-react";
import { TaskNotifier } from "@/components/tasks/notifications";
import { PushSync } from "./push-sync";
import { useSession } from "./session";
import { cn } from "@/lib/utils";

function NavLink({ href, icon: Icon, children }: { href: string; icon?: React.ElementType; children: React.ReactNode }) {
  const pathname = usePathname();
  const active = href === "/" ? pathname === "/" : pathname === href || pathname.startsWith(`${href}/`);
  return (
    <Link
      href={href}
      className={cn(
        "flex items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted-foreground hover:bg-muted hover:text-foreground",
        active && "bg-muted font-medium text-foreground",
      )}
    >
      {Icon && <Icon className="size-4" />}
      <span className="truncate">{children}</span>
    </Link>
  );
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="space-y-1">
      <p className="px-2 text-xs font-medium tracking-wide text-muted-foreground uppercase">{title}</p>
      {children}
    </div>
  );
}

export function AppShell({ children }: { children: React.ReactNode }) {
  const { me, logout } = useSession();
  // Phones: the navigation folds into a menu.
  const [open, setOpen] = useState(false);
  const closeOnLink = (e: React.MouseEvent) => {
    if ((e.target as HTMLElement).closest("a")) setOpen(false);
  };
  return (
    <div className="flex min-h-svh flex-col md:flex-row">
      <TaskNotifier userId={me.id} />
      <PushSync userId={me.id} />
      <aside
        className="flex shrink-0 flex-col gap-5 border-b bg-sidebar p-3 md:sticky md:top-0 md:h-svh md:w-60 md:overflow-y-auto md:border-r md:border-b-0"
        onClick={closeOnLink}
      >
        <div className="flex items-center justify-between">
          <Link href="/" className="px-2 text-base font-semibold tracking-tight">
            Codeport
          </Link>
          <button
            type="button"
            className="rounded-md p-1.5 text-muted-foreground hover:bg-muted md:hidden"
            aria-label={open ? "Close menu" : "Open menu"}
            aria-expanded={open}
            onClick={() => setOpen((o) => !o)}
          >
            {open ? <X className="size-5" /> : <Menu className="size-5" />}
          </button>
        </div>
        <nav className={cn("flex-col gap-4 md:flex", open ? "flex" : "hidden")}>
          <div className="space-y-1">
            <NavLink href="/" icon={LayoutDashboard}>
              Dashboard
            </NavLink>
          </div>
          <Section title="Workspaces">
            {me.workspaces.length === 0 && <p className="px-2 text-xs text-muted-foreground">None yet</p>}
            {me.workspaces.map((w) => (
              <NavLink key={w.slug} href={`/w/${w.slug}`} icon={Boxes}>
                {w.name}
              </NavLink>
            ))}
          </Section>
          {me.is_admin && (
            <Section title="Admin">
              <NavLink href="/admin/users" icon={Users}>
                Users
              </NavLink>
              <NavLink href="/admin/workspaces" icon={Boxes}>
                Workspaces
              </NavLink>
              <NavLink href="/admin/folders" icon={FolderTree}>
                Folders
              </NavLink>
              <NavLink href="/admin/settings" icon={Settings}>
                Settings
              </NavLink>
              <NavLink href="/admin/usage" icon={BarChart3}>
                Usage
              </NavLink>
              <NavLink href="/admin/audit" icon={ScrollText}>
                Audit log
              </NavLink>
            </Section>
          )}
        </nav>
        <div className={cn("mt-auto space-y-1 border-t pt-3 md:block", open ? "block" : "hidden")}>
          <NavLink href="/account" icon={UserRound}>
            {me.display_name || me.username}
          </NavLink>
          {me.totp_enabled && (
            <p className="flex items-center gap-1 px-2 text-xs text-muted-foreground">
              <ShieldCheck className="size-3" /> 2FA on
            </p>
          )}
          <button
            type="button"
            onClick={logout}
            className="flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-sm text-muted-foreground hover:bg-muted hover:text-foreground"
          >
            <LogOut className="size-4" /> Sign out
          </button>
        </div>
      </aside>
      <main className="min-w-0 flex-1 p-4 md:p-8">
        <div className="mx-auto max-w-5xl space-y-6">{children}</div>
      </main>
    </div>
  );
}
