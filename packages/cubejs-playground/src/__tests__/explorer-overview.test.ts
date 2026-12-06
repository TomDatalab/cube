import { describe, expect, it } from 'vitest';

import type { DashboardSummary, Folder, WorkspaceSummary } from '../pages/Explorer/dashboards';
import { overviewStats, overviewTotals, searchOverview } from '../pages/Explorer/overview';
import { since } from '../pages/Explorer/ExplorerOverview';

const NOW = Date.parse('2026-12-06T12:00:00Z');
const ws = (id: string, name: string, org = 'o1', orgName = 'Acme'): WorkspaceSummary => ({
  id, name, organizationId: org, organizationName: orgName,
});
const item = (id: string, name: string, workspaceId: string, updatedAt?: string, folderId: string | null = null): DashboardSummary => ({
  id, name, workspaceId, folderId, version: 1, canWrite: true, updatedAt,
});
const folder = (id: string, name: string, workspaceId: string): Folder => ({
  id, name, workspaceId, parentId: null,
} as Folder);

const WORKSPACES = [ws('w2', 'Sales'), ws('w1', 'Finance'), ws('w3', 'Ops', 'o2', 'Beta')];
const LISTINGS = {
  w1: { dashboards: [item('d1', 'Revenue', 'w1', '2026-12-05T10:00:00Z', 'f1'), item('d2', 'Costs', 'w1', '2026-10-01T00:00:00Z')], folders: [folder('f1', 'Board', 'w1')] },
  w2: { dashboards: [item('d3', 'Pipeline revenue', 'w2', '2026-12-06T11:00:00Z')], folders: [] },
};

describe('the Data Explorer overview', () => {
  it('counts each organization and workspace, sorted by name', () => {
    const orgs = overviewStats(WORKSPACES, LISTINGS);
    expect(orgs.map((o) => o.name)).toEqual(['Acme', 'Beta']);
    expect(orgs[0].workspaces.map((w) => [w.workspace.name, w.items, w.folders])).toEqual([['Finance', 2, 1], ['Sales', 1, 0]]);
    expect(orgs[0]).toMatchObject({ items: 3, folders: 1 });
    // Not loaded yet: unknown, not zero.
    expect(orgs[1].workspaces[0]).toMatchObject({ items: null, folders: null });
    expect(orgs[0].workspaces[0].updatedAt).toBe(Date.parse('2026-12-05T10:00:00Z'));
  });

  it('totals everything, with the recent changes and the workspaces still loading', () => {
    const totals = overviewTotals(overviewStats(WORKSPACES, LISTINGS), LISTINGS, NOW);
    expect(totals).toEqual({
      organizations: 2, workspaces: 3, items: 3, folders: 1, recent: 2, pending: 1,
    });
  });

  it('searches workspaces and items by name, with where each item is', () => {
    expect(searchOverview(WORKSPACES, LISTINGS, '  ')).toEqual([]);
    const hits = searchOverview(WORKSPACES, LISTINGS, 'REVENUE');
    expect(hits.map((h) => (h.kind === 'item' ? h.item.name : h.workspace.name))).toEqual(['Pipeline revenue', 'Revenue']);
    expect(hits[1]).toMatchObject({ kind: 'item', folder: 'Board' });
    expect(searchOverview(WORKSPACES, LISTINGS, 'beta').map((h) => h.kind)).toEqual(['workspace']);
  });

  it('says how long ago', () => {
    expect(since(null, NOW)).toBe('—');
    expect(since(NOW - 10_000, NOW)).toBe('just now');
    expect(since(NOW - 5 * 60_000, NOW)).toBe('5 min ago');
    expect(since(NOW - 3 * 3_600_000, NOW)).toBe('3 h ago');
    expect(since(NOW - 2 * 86_400_000, NOW)).toBe('2 d ago');
  });
});
