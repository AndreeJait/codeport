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

/** Mirrors the daemon's RBAC (DESIGN §3.1). Admins act as owners. */
export function can(role: Role | null, isAdmin: boolean, action: "view" | "operate" | "manage"): boolean {
  const rank = { viewer: 1, editor: 2, owner: 3 };
  const need = { view: 1, operate: 2, manage: 3 }[action];
  return isAdmin || (role !== null && rank[role] >= need);
}
