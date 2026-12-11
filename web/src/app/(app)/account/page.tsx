"use client";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { DevicesCard, PasswordForm, ProfileCard, TwoFactorCard } from "@/components/app/account";
import { PageHeader } from "@/components/app/form";
import { PushCard } from "@/components/app/push-card";

export default function AccountPage() {
  return (
    <>
      <PageHeader title="Account" description="Your profile, password, two-factor authentication, notifications and devices." />
      <ProfileCard />
      <Card>
        <CardHeader>
          <CardTitle>Password</CardTitle>
          <CardDescription>Changing it signs out your other devices.</CardDescription>
        </CardHeader>
        <CardContent>
          <PasswordForm />
        </CardContent>
      </Card>
      <TwoFactorCard />
      <PushCard />
      <DevicesCard />
    </>
  );
}
