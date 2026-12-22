// The Data Explorer's overview, shown before a workspace is picked: how many workspaces, items
// (dashboards or forms) and folders each organization has, and a search over every item's name.

import type { DashboardSummary, Folder, WorkspaceSummary } from './dashboards';

export type WorkspaceListing = { dashboards: DashboardSummary[]; folders: Folder[] };

export type WorkspaceStats = {
  workspace: WorkspaceSummary;
  // null while the workspace's listing has not come (or failed).
  items: number | null;
  folders: number | null;
  // The newest `updatedAt` of its items, in ms.
  updatedAt: number | null;
};

export type OrganizationStats = {
  id: string;
  name: string;
  workspaces: WorkspaceStats[];
  items: number;
  folders: number;
};

export type OverviewTotals = {
  organizations: number;
  workspaces: number;
  items: number;
  folders: number;
  // Items changed in the last `RECENT_DAYS` days.
  recent: number;
  // Workspaces whose listing has not come yet.
  pending: number;
};

export const RECENT_DAYS = 7;

const time = (iso?: string) => {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(t) ? t : null;
};

/** Per organization (by name), its workspaces (by name) with their counts. */
export function overviewStats(
  workspaces: WorkspaceSummary[],
  listings: Record<string, WorkspaceListing | undefined>,
): OrganizationStats[] {
  const orgs = new Map<string, OrganizationStats>();
  workspaces.forEach((w) => {
    const l = listings[w.id];
    const newest = l?.dashboards.reduce<number | null>((m, d) => {
      const t = time(d.updatedAt);
      return t != null && (m == null || t > m) ? t : m;
    }, null) ?? null;
    const stats: WorkspaceStats = {
      workspace: w,
      items: l ? l.dashboards.length : null,
      folders: l ? l.folders.length : null,
      updatedAt: newest,
    };
    const org = orgs.get(w.organizationId) ?? {
      id: w.organizationId, name: w.organizationName, workspaces: [], items: 0, folders: 0,
    };
    org.workspaces.push(stats);
    org.items += stats.items ?? 0;
    org.folders += stats.folders ?? 0;
    orgs.set(w.organizationId, org);
  });
  const byName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name);
  return [...orgs.values()]
    .map((o) => ({ ...o, workspaces: o.workspaces.sort((a, b) => byName(a.workspace, b.workspace)) }))
    .sort(byName);
}

export function overviewTotals(
  orgs: OrganizationStats[],
  listings: Record<string, WorkspaceListing | undefined>,
  nowMs: number,
): OverviewTotals {
  const since = nowMs - RECENT_DAYS * 86_400_000;
  const all = orgs.flatMap((o) => o.workspaces);
  return {
    organizations: orgs.length,
    workspaces: all.length,
    items: orgs.reduce((n, o) => n + o.items, 0),
    folders: orgs.reduce((n, o) => n + o.folders, 0),
    recent: all.reduce(
      (n, w) => n + (listings[w.workspace.id]?.dashboards.filter((d) => (time(d.updatedAt) ?? 0) >= since).length ?? 0),
      0,
    ),
    pending: all.filter((w) => w.items == null).length,
  };
}

export type SearchHit =
  | { kind: 'workspace'; workspace: WorkspaceSummary }
  | { kind: 'item'; workspace: WorkspaceSummary; item: DashboardSummary; folder: string | null };

/** The workspaces and items whose name (or organization's) holds `query`, at most `limit` items. */
export function searchOverview(
  workspaces: WorkspaceSummary[],
  listings: Record<string, WorkspaceListing | undefined>,
  query: string,
  limit = 50,
): SearchHit[] {
  const term = query.trim().toLowerCase();
  if (!term) return [];
  const has = (s: string) => s.toLowerCase().includes(term);
  const hits: SearchHit[] = workspaces
    .filter((w) => has(w.name) || has(w.organizationName))
    .sort((a, b) => a.name.localeCompare(b.name))
    .map((workspace) => ({ kind: 'workspace', workspace }));
  const items: SearchHit[] = [];
  workspaces.forEach((workspace) => {
    const l = listings[workspace.id];
    if (!l) return;
    const folders = new Map(l.folders.map((f) => [f.id, f.name]));
    l.dashboards.filter((d) => has(d.name)).forEach((item) => {
      items.push({ kind: 'item', workspace, item, folder: item.folderId ? folders.get(item.folderId) ?? null : null });
    });
  });
  items.sort((a, b) => (a.kind === 'item' && b.kind === 'item' ? a.item.name.localeCompare(b.item.name) : 0));
  return [...hits, ...items.slice(0, limit)];
}
