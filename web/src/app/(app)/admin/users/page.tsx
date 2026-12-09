"use client";

import { useCallback, useEffect, useState } from "react";
import { MoreHorizontal } from "lucide-react";
import { api, formatTime } from "@/lib/api";
import type { AdminUser } from "@/lib/types";
import { useSession } from "@/components/app/session";
import { Field, PageHeader, SecretBlock, useAction } from "@/components/app/form";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from "@/components/ui/dropdown-menu";
import { Switch } from "@/components/ui/switch";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table";

export default function UsersPage() {
  const { me } = useSession();
  const [users, setUsers] = useState<AdminUser[]>([]);
  const [creating, setCreating] = useState(false);
  const [isAdmin, setIsAdmin] = useState(false);
  const [secret, setSecret] = useState<{ title: string; value: string } | null>(null);
  const { busy, run } = useAction();
  const load = useCallback(() => api<AdminUser[]>("/admin/users").then(setUsers), []);
  useEffect(() => {
    load().catch(() => undefined);
  }, [load]);

  const act = (u: AdminUser, label: string, fn: () => Promise<unknown>) =>
    run(async () => {
      await fn();
      await load();
    }, `${label}: ${u.username}`);

  return (
    <>
      <PageHeader title="Users" description="Only administrators create accounts. New users choose their own password at first sign-in.">
        <Button onClick={() => { setIsAdmin(false); setCreating(true); }}>New user</Button>
      </PageHeader>
      <Card>
        <CardContent>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>User</TableHead>
                <TableHead>Status</TableHead>
                <TableHead>Created</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {users.map((u) => (
                <TableRow key={u.id}>
                  <TableCell>
                    <div className="font-medium">{u.display_name || u.username}</div>
                    <div className="font-mono text-xs text-muted-foreground">{u.username}</div>
                  </TableCell>
                  <TableCell className="space-x-1">
                    {u.is_admin && <Badge>admin</Badge>}
                    {u.totp_enabled && <Badge variant="outline">2FA</Badge>}
                    {u.disabled && <Badge variant="destructive">disabled</Badge>}
                    {u.locked_until && <Badge variant="destructive">locked</Badge>}
                    {u.must_change_password && <Badge variant="secondary">password pending</Badge>}
                  </TableCell>
                  <TableCell>{formatTime(u.created_at)}</TableCell>
                  <TableCell className="text-right">
                    <DropdownMenu>
                      <DropdownMenuTrigger render={<Button size="icon-sm" variant="ghost" aria-label={`Actions for ${u.username}`} />}>
                        <MoreHorizontal />
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="end">
                        <DropdownMenuItem
                          onClick={() =>
                            run(async () => {
                              const r = await api<{ temporary_password: string }>(`/admin/users/${u.id}/reset-password`, "POST");
                              setSecret({ title: `Temporary password for ${u.username}`, value: r.temporary_password });
                              await load();
                            })
                          }
                        >
                          Reset password
                        </DropdownMenuItem>
                        <DropdownMenuItem disabled={!u.totp_enabled} onClick={() => act(u, "2FA reset", () => api(`/admin/users/${u.id}/reset-2fa`, "POST"))}>
                          Reset 2FA
                        </DropdownMenuItem>
                        <DropdownMenuItem disabled={!u.locked_until} onClick={() => act(u, "Unlocked", () => api(`/admin/users/${u.id}/unlock`, "POST"))}>
                          Unlock
                        </DropdownMenuItem>
                        <DropdownMenuItem onClick={() => act(u, "Signed out", () => api(`/admin/users/${u.id}/revoke-sessions`, "POST"))}>
                          Sign out everywhere
                        </DropdownMenuItem>
                        <DropdownMenuSeparator />
                        <DropdownMenuItem
                          disabled={u.id === me.id}
                          onClick={() => act(u, u.is_admin ? "Admin removed" : "Made admin", () => api(`/admin/users/${u.id}`, "PATCH", { is_admin: !u.is_admin }))}
                        >
                          {u.is_admin ? "Remove admin" : "Make admin"}
                        </DropdownMenuItem>
                        <DropdownMenuItem
                          variant="destructive"
                          disabled={u.id === me.id}
                          onClick={() => act(u, u.disabled ? "Enabled" : "Disabled", () => api(`/admin/users/${u.id}`, "PATCH", { disabled: !u.disabled }))}
                        >
                          {u.disabled ? "Enable" : "Disable"}
                        </DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </CardContent>
      </Card>

      <Dialog open={creating} onOpenChange={setCreating}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>New user</DialogTitle>
            <DialogDescription>A temporary password is generated; they must change it at first sign-in.</DialogDescription>
          </DialogHeader>
          <form
            className="grid gap-4"
            onSubmit={(e) => {
              e.preventDefault();
              const f = new FormData(e.currentTarget);
              run(async () => {
                const r = await api<{ user: AdminUser; temporary_password: string | null }>("/admin/users", "POST", {
                  username: f.get("username"),
                  display_name: f.get("display_name"),
                  is_admin: isAdmin,
                });
                setCreating(false);
                if (r.temporary_password) setSecret({ title: `Temporary password for ${r.user.username}`, value: r.temporary_password });
                await load();
              }, "User created");
            }}
          >
            <Field id="new_username" name="username" label="Username" hint="a–z, 0–9, '.', '_' or '-'" autoCapitalize="none" required />
            <Field id="new_display" name="display_name" label="Display name" />
            <label className="flex items-center gap-2 text-sm">
              <Switch checked={isAdmin} onCheckedChange={setIsAdmin} /> Administrator
            </label>
            <Button type="submit" disabled={busy}>
              Create
            </Button>
          </form>
        </DialogContent>
      </Dialog>

      <Dialog open={secret !== null} onOpenChange={(o) => !o && setSecret(null)}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{secret?.title}</DialogTitle>
            <DialogDescription>Shown once. Hand it over securely; it must be changed at first sign-in.</DialogDescription>
          </DialogHeader>
          {secret && <SecretBlock value={secret.value} />}
        </DialogContent>
      </Dialog>
    </>
  );
}
