"use client";

import { useCallback, useEffect, useState } from "react";
import { api, errorMessage } from "@/lib/api";
import type { Member, Project, Workspace } from "@/lib/types";

export function useWorkspace(slug: string) {
  const [ws, setWs] = useState<Workspace | null>(null);
  const [members, setMembers] = useState<Member[]>([]);
  const [projects, setProjects] = useState<Project[]>([]);
  const [error, setError] = useState<string | null>(null);
  const load = useCallback(
    () =>
      Promise.all([
        api<Workspace>(`/workspaces/${slug}`),
        api<Member[]>(`/workspaces/${slug}/members`),
        api<Project[]>(`/workspaces/${slug}/projects`),
      ]).then(
        ([w, m, p]) => {
          setWs(w);
          setMembers(m);
          setProjects(p);
          setError(null);
        },
        (e) => setError(errorMessage(e)),
      ),
    [slug],
  );
  useEffect(() => {
    load();
  }, [load]);
  return { ws, members, projects, error, reload: load };
}
