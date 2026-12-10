"use client";

import { PageHeader } from "@/components/app/form";
import { UsageReport } from "@/components/usage/usage-report";

export default function AdminUsagePage() {
  return (
    <>
      <PageHeader title="Usage" description="Claude usage across every project on this server." />
      <UsageReport path="/admin/usage" groups={["workspace", "user", "project", "day"]} />
    </>
  );
}
