"use client";

import { useSession } from "@/components/app/session";

/** Admin screens. The daemon enforces admin rights; this only hides the UI. */
export default function AdminLayout({ children }: { children: React.ReactNode }) {
  const { me } = useSession();
  if (!me.is_admin) return <p className="text-sm text-muted-foreground">Administrators only.</p>;
  return <>{children}</>;
}
