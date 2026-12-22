// The Files overview's numbers: per organization, its workspaces with what their storage folders
// hold (only the workspaces with a folder the caller reads), and the totals.

import type { WorkspaceSummary } from '../Explorer/dashboards';
import type { StorageWorkspaceStats } from './storageApi';

export type StorageWorkspaceCard = StorageWorkspaceStats & { workspace: WorkspaceSummary; modifiedMs: number | null };

export type StorageOrganization = {
  id: string;
  name: string;
  workspaces: StorageWorkspaceCard[];
  files: number;
  bytes: number;
};

export type StorageTotals = {
  organizations: number;
  workspaces: number;
  folders: number;
  files: number;
  bytes: number;
  // Workspaces with a file changed in the last `RECENT_DAYS` days.
  active: number;
};

export const RECENT_DAYS = 7;

const time = (iso: string | null) => {
  const t = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(t) ? t : null;
};

export function storageOrganizations(workspaces: WorkspaceSummary[], stats: StorageWorkspaceStats[]): StorageOrganization[] {
  const byId = new Map(stats.map((s) => [s.id, s]));
  const orgs = new Map<string, StorageOrganization>();
  workspaces.forEach((workspace) => {
    const s = byId.get(workspace.id);
    if (!s) return;
    const org = orgs.get(workspace.organizationId) ?? {
      id: workspace.organizationId, name: workspace.organizationName, workspaces: [], files: 0, bytes: 0,
    };
    org.workspaces.push({ ...s, workspace, modifiedMs: time(s.modified) });
    org.files += s.files;
    org.bytes += s.bytes;
    orgs.set(workspace.organizationId, org);
  });
  const byName = (a: { name: string }, b: { name: string }) => a.name.localeCompare(b.name);
  return [...orgs.values()]
    .map((o) => ({ ...o, workspaces: o.workspaces.sort((a, b) => byName(a.workspace, b.workspace)) }))
    .sort(byName);
}

export function storageTotals(orgs: StorageOrganization[], nowMs: number): StorageTotals {
  const all = orgs.flatMap((o) => o.workspaces);
  const since = nowMs - RECENT_DAYS * 86_400_000;
  return {
    organizations: orgs.length,
    workspaces: all.length,
    folders: all.reduce((n, w) => n + w.folders, 0),
    files: all.reduce((n, w) => n + w.files, 0),
    bytes: all.reduce((n, w) => n + w.bytes, 0),
    active: all.filter((w) => (w.modifiedMs ?? 0) >= since).length,
  };
}
