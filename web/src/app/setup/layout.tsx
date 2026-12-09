import { Suspense } from "react";
import { SessionProvider } from "@/components/app/session";

/** Account requirements (password change, 2FA enrollment) before using the app. */
export default function SetupLayout({ children }: LayoutProps<"/setup">) {
  return (
    <Suspense>
      <SessionProvider setup>
      <main className="mx-auto flex min-h-svh max-w-md flex-col justify-center gap-6 p-6">{children}</main>
      </SessionProvider>
    </Suspense>
  );
}
