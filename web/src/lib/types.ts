// Shapes returned by the daemon API (daemon/crates/api/src/routes).

export type Role = "owner" | "editor" | "viewer";

export interface WorkspaceRef {
  slug: string;
  name: string;
  role: Role | null;
}

export interface Me {
  id: number;
  username: string;
  display_name: string;
  is_admin: boolean;
  totp_enabled: boolean;
  recovery_codes_left: number;
  must_change_password: boolean;
  two_factor_required: boolean;
  access_mode: "local" | "private" | "public";
  /** Who may open web terminals. */
  terminal: "off" | "admins" | "editors";
  workspaces: WorkspaceRef[];
}

export interface AdminUser {
  id: number;
  username: string;
  display_name: string;
  is_admin: boolean;
  totp_enabled: boolean;
  must_change_password: boolean;
  disabled: boolean;
  locked_until: number | null;
  failed_logins: number;
  created_at: number;
}

export interface Workspace {
  slug: string;
  name: string;
  role: Role | null;
  default_model: string | null;
  default_permission_mode: string;
  allow_bash: boolean;
  ask_rules: string[];
  deny_rules: string[];
  attribution_enabled: boolean;
  budget_usd_per_task: number | null;
  max_concurrent: number | null;
  require_2fa: boolean;
  created_at: number;
}

export interface Member {
  user_id: number;
  username: string;
  display_name: string;
  role: Role;
  added_at: number;
}

export interface Root {
  id: number;
  path: string;
  label: string;
  enabled: boolean;
  exists: boolean;
}

export interface Project {
  id: number;
  root_id: number;
  path: string;
  name: string;
  created_at: number;
}

export interface Browse {
  path: string;
  rel: string;
  entries: { name: string; path: string; project_id: number | null }[];
}

export interface DeviceSession {
  id: number;
  ip: string | null;
  user_agent: string | null;
  created_at: number;
  last_seen_at: number;
  expires_at: number;
  current: boolean;
}

export interface PushPrefs {
  tasks: boolean;
  permissions: boolean;
  replies: boolean;
}

export interface PushDevice {
  id: number;
  label: string;
  created_at: number;
  last_ok_at: number | null;
  failures: number;
  current: boolean;
}

export interface PushInfo {
  available: boolean;
  public_key: string | null;
  prefs: PushPrefs;
  devices: PushDevice[];
}

export interface AuditEntry {
  id: number;
  user_id: number | null;
  username: string | null;
  ip: string | null;
  action: string;
  target: string | null;
  payload: unknown;
  at: number;
}

export interface AdminSettings {
  require_2fa: boolean;
  access_mode: string;
  public_url: string | null;
  cf_access: boolean;
}

export const PERMISSION_MODES = ["default", "acceptEdits", "plan", "bypassPermissions"] as const;

/** Modes offered when starting a session (the CLI's names; `manual` = `default`). */
export const SESSION_MODES = [
  { value: "acceptEdits", label: "Accept edits", hint: "Edits run; commands ask" },
  { value: "manual", label: "Ask for everything", hint: "Every edit and command asks" },
  { value: "plan", label: "Plan only", hint: "Read and plan, no changes" },
  { value: "auto", label: "Auto", hint: "Claude decides what needs asking" },
  { value: "bypassPermissions", label: "Bypass (admins)", hint: "Nothing asks. Admins only" },
] as const;

// ---- Claude sessions (daemon/crates/api/src/routes/sessions.rs, live.rs)

export interface SessionSummary {
  session_id: string;
  cwd: string | null;
  title: string | null;
  first_prompt: string | null;
  last_prompt: string | null;
  model: string | null;
  git_branch: string | null;
  cli_version: string | null;
  permission_mode: string | null;
  started_at: number | null;
  last_activity: number | null;
  message_count: number;
  cost_usd: number | null;
  origin: "cli" | "web" | "task";
  started_by_user_id: number | null;
  started_by: string | null;
}

export interface WorkspaceSession extends SessionSummary {
  project_id: number;
  project_name: string;
}

export interface SessionDetail extends SessionSummary {
  workspace: string;
  project_id: number;
  role: Role | null;
  can_operate: boolean;
}

export type Block =
  | { type: "text"; text: string }
  | { type: "thinking"; thinking: string }
  | { type: "tool_use"; id: string; name: string; input: unknown }
  | { type: "tool_result"; tool_use_id: string; content: string; is_error: boolean; images: number; truncated: boolean }
  | { type: "image"; media_type: string | null }
  | { type: "other"; kind: string };

export type Entry = { uuid: string; timestamp: string | null } & (
  | { role: "user"; blocks: Block[] }
  | { role: "assistant"; message_id: string | null; model: string | null; blocks: Block[] }
  | { role: "system"; subtype: string | null; level: string | null; content: string | null }
);

export interface History {
  total: number;
  start: number;
  entries: Entry[];
  skipped_lines: number;
  sent_by: Record<string, string>;
}

export interface PermissionRequest {
  request_id: string;
  tool_name: string;
  display_name: string | null;
  input: unknown;
  description: string | null;
  decision_reason: string | null;
  tool_use_id: string | null;
  suggestions: unknown;
}

export interface LiveState {
  session_id: string;
  alive: boolean;
  busy: boolean;
  pending_permissions: PermissionRequest[];
  model?: string | null;
  permission_mode?: string | null;
  started_by?: number;
  last_seq?: number;
  exit_code?: number | null;
}

export type LiveEvent = { seq: number; at: number } & (
  | { kind: "claude"; data: Record<string, unknown> }
  | { kind: "prompt"; user_id: number; text: string }
  | { kind: "permission_resolved"; request_id: string; by_user_id: number | null; allowed: boolean }
  | { kind: "state"; state: LiveState }
  | { kind: "stderr"; line: string }
);

/** Mirrors the daemon's RBAC (DESIGN §3.1). Admins act as owners. */
export function can(role: Role | null, isAdmin: boolean, action: "view" | "operate" | "manage"): boolean {
  const rank = { viewer: 1, editor: 2, owner: 3 };
  const need = { view: 1, operate: 2, manage: 3 }[action];
  return isAdmin || (role !== null && rank[role] >= need);
}

// ---- Files & changes (daemon/crates/api/src/routes/files.rs, git.rs)

export interface TreeEntry {
  name: string;
  kind: "dir" | "file" | "symlink" | "other";
  size: number | null;
  modified: number | null;
}

export interface Tree {
  path: string;
  entries: TreeEntry[];
  truncated: boolean;
}

export interface FileView {
  path: string;
  size: number;
  modified: number | null;
  binary: boolean;
  truncated: boolean;
  content: string | null;
}

export interface GitFile {
  path: string;
  orig_path: string | null;
  status: "modified" | "added" | "deleted" | "renamed" | "copied" | "untracked" | "conflicted" | "type_changed";
  staged: boolean;
  additions: number | null;
  deletions: number | null;
}

export interface GitStatus {
  head: string | null;
  branch: string | null;
  upstream: string | null;
  ahead: number;
  behind: number;
  files: GitFile[];
}

export interface GitDiff {
  path: string;
  patch: string;
  binary: boolean;
  too_large: boolean;
}

// ---- Tasks & usage (daemon/crates/api/src/routes/tasks.rs)

export type TaskStatus = "queued" | "running" | "succeeded" | "failed" | "cancelled";

export interface Task {
  id: number;
  workspace_id: number;
  workspace?: string;
  project_id: number;
  project_name: string;
  created_by: number | null;
  created_by_name: string | null;
  title: string;
  prompt: string;
  model: string | null;
  permission_mode: string;
  budget_usd: number | null;
  use_worktree: boolean;
  worktree: string | null;
  branch: string | null;
  session_id: string | null;
  status: TaskStatus;
  created_at: number;
  started_at: number | null;
  finished_at: number | null;
  cost_usd: number | null;
  duration_ms: number | null;
  num_turns: number | null;
  result: string | null;
  error: string | null;
  /** What started it: a schedule or a webhook (both null: a person). */
  schedule_id: number | null;
  schedule_name: string | null;
  webhook_id: number | null;
  webhook_name: string | null;
  needs_input?: boolean;
  can_manage?: boolean;
}

// ---- Automation (daemon/crates/api/src/routes/automation.rs)

interface AutomationBase {
  id: number;
  workspace_id: number;
  workspace: string;
  project_id: number;
  project_name: string;
  created_by: number;
  created_by_name: string;
  name: string;
  prompt: string;
  model: string | null;
  permission_mode: string | null;
  budget_usd: number | null;
  use_worktree: boolean;
  enabled: boolean;
  created_at: number;
  updated_at: number;
  can_manage: boolean;
}

export interface Schedule extends AutomationBase {
  cron: string;
  timezone: string;
  description: string;
  next_run_at: number | null;
  last_run_at: number | null;
  last_task_id: number | null;
  last_error: string | null;
}

export interface Webhook extends AutomationBase {
  max_queued: number;
  last_used_at: number | null;
  /** `/api/hooks/{id}` */
  path: string;
  /** Only right after creating or rotating. */
  token?: string;
}

export interface UsageRow {
  key: string | null;
  sessions: number;
  messages: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  cost_usd: number | null;
  sessions_without_cost: number;
}

export interface TerminalInfo {
  id: string;
  kind: "shell" | "claude";
  title: string;
  workspace: string;
  project_id: number;
  /** The Claude session this terminal resumes. */
  resume: string | null;
  created_at: number;
  alive: boolean;
  exit_code: number | null;
  /** Browsers attached right now. */
  attached: number;
}

export interface ProjectTerminals {
  allowed: boolean;
  policy: "off" | "admins" | "editors";
  terminals: TerminalInfo[];
}
