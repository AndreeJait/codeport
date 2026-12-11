"use client";

import { useState } from "react";
import { api } from "@/lib/api";
import type { Project, Webhook, Workspace } from "@/lib/types";
import { Field, SecretBlock, useAction } from "@/components/app/form";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { Textarea } from "@/components/ui/textarea";
import { RunFields, initialRunFields, runFieldsBody } from "./run-fields";

/** Create (`webhook` unset) or edit a webhook. A new token is handed to `onToken`. */
export function WebhookDialog({
  ws,
  projects,
  isAdmin,
  webhook,
  open,
  onOpenChange,
  onSaved,
  onToken,
}: {
  ws: Workspace;
  projects: Project[];
  isAdmin: boolean;
  webhook?: Webhook;
  open: boolean;
  onOpenChange: (o: boolean) => void;
  onSaved: () => void;
  onToken: (w: Webhook) => void;
}) {
  const { busy, run } = useAction();
  const [name, setName] = useState(webhook?.name ?? "");
  const [prompt, setPrompt] = useState(webhook?.prompt ?? "");
  const [maxQueued, setMaxQueued] = useState(String(webhook?.max_queued ?? 3));
  const [enabled, setEnabled] = useState(webhook?.enabled ?? true);
  const [fields, setFields] = useState(() => initialRunFields(ws, projects, webhook));

  async function submit(e: React.FormEvent) {
    e.preventDefault();
    const body = { name: name.trim(), prompt: prompt.trim(), max_queued: Number(maxQueued), enabled, ...runFieldsBody(fields) };
    let created: Webhook | null = null;
    const ok = await run(async () => {
      if (webhook) await api(`/webhooks/${webhook.id}`, "PUT", body);
      else created = await api<Webhook>(`/workspaces/${ws.slug}/webhooks`, "POST", body);
    }, webhook ? "Webhook saved" : "Webhook created");
    if (ok) {
      onOpenChange(false);
      onSaved();
      if (created) onToken(created);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="max-h-[90vh] overflow-y-auto sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{webhook ? "Edit webhook" : "New webhook"}</DialogTitle>
          <DialogDescription>
            Lets another tool (n8n, CI, a script) queue a background task with a secret token.{" "}
            {webhook
              ? `It runs as ${webhook.created_by_name}, whose workspace role is checked on every run.`
              : "It runs as you, and your workspace role is checked on every run."}
          </DialogDescription>
        </DialogHeader>
        <form className="grid gap-4" onSubmit={submit}>
          <Field id="wh-name" label="Name" required value={name} onChange={(e) => setName(e.target.value)} placeholder="Triage new issues" />
          <div className="grid gap-1.5">
            <Label htmlFor="wh-prompt">Prompt template (optional)</Label>
            <Textarea
              id="wh-prompt"
              rows={4}
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
              placeholder={"Review this issue and propose a fix:\n\n{{input}}"}
            />
            <p className="text-xs text-muted-foreground">
              <code>{"{{input}}"}</code> is replaced by the caller&apos;s <code>input</code>; without it the input is added at the end. Treat the
              input as untrusted text: whoever has the token decides what Claude reads.
            </p>
          </div>
          <RunFields id="wh" ws={ws} projects={projects} isAdmin={isAdmin} value={fields} onChange={setFields} />
          <Field
            id="wh-max"
            label="Most runs queued or running at once"
            type="number"
            min={1}
            max={20}
            value={maxQueued}
            onChange={(e) => setMaxQueued(e.target.value)}
          />
          <label className="flex items-center gap-3 text-sm">
            <Switch checked={enabled} onCheckedChange={setEnabled} /> Enabled
          </label>
          <Button type="submit" disabled={busy || !name.trim() || !fields.projectId}>
            {webhook ? "Save" : "Create webhook"}
          </Button>
        </form>
      </DialogContent>
    </Dialog>
  );
}

/** Shows a webhook's token once, with ready-to-use call examples. */
export function WebhookTokenDialog({ webhook, onClose }: { webhook: Webhook | null; onClose: () => void }) {
  const url = webhook ? `${typeof window === "undefined" ? "" : window.location.origin}${webhook.path}` : "";
  const curl = webhook
    ? `curl -X POST '${url}' \\\n  -H 'Authorization: Bearer ${webhook.token}' \\\n  -H 'Content-Type: application/json' \\\n  -d '{"input": "Describe the job here"}'`
    : "";
  return (
    <Dialog open={webhook !== null} onOpenChange={(o) => !o && onClose()}>
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>Webhook token</DialogTitle>
          <DialogDescription>Copy it now. It is shown only once; rotate the webhook to get a new one.</DialogDescription>
        </DialogHeader>
        {webhook && (
          <div className="grid gap-3 text-sm">
            <div className="grid gap-1">
              <Label>URL</Label>
              <SecretBlock value={url} />
            </div>
            <div className="grid gap-1">
              <Label>Token</Label>
              <SecretBlock value={webhook.token ?? ""} />
            </div>
            <div className="grid gap-1">
              <Label>Example</Label>
              <SecretBlock value={curl} />
            </div>
            <p className="text-xs text-muted-foreground">
              The reply has a <code>status_url</code> you can poll with the same token. Add <code>&quot;callback_url&quot;</code> to the body to
              get the result posted back when the task ends. In n8n, use an HTTP Request node with a Bearer header.
            </p>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
