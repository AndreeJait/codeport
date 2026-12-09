import { Suspense } from "react";
import { SessionProvider } from "@/components/app/session";
import { AppShell } from "@/components/app/shell";

export default function AppLayout({ children }: LayoutProps<"/">) {
  return (
    <Suspense>
      <SessionProvider>
      <AppShell>{children}</AppShell>
      </SessionProvider>
    </Suspense>
  );
}
