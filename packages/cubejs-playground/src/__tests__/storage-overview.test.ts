import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));

// eslint-disable-next-line import/first
import type { WorkspaceSummary } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import { fetchStorageOverview } from '../pages/Storage/storageApi';
// eslint-disable-next-line import/first
import { storageOrganizations, storageTotals } from '../pages/Storage/storageOverview';

const NOW = Date.parse('2026-12-06T12:00:00Z');
const ws = (id: string, name: string, org = 'o1', orgName = 'Acme'): WorkspaceSummary => ({
  id, name, organizationId: org, organizationName: orgName,
});
const stats = (id: string, files: number, bytes: number, modified: string | null) => ({
  id, folders: 2, files, bytes, modified, rootId: `${id}-public`,
});

afterEach(() => vi.unstubAllGlobals());

describe('the Files overview', () => {
  it('groups the workspaces with storage by organization, by name', () => {
    const orgs = storageOrganizations(
      [ws('w2', 'Sales'), ws('w1', 'Finance'), ws('w3', 'Ops', 'o2', 'Beta'), ws('w4', 'Hidden')],
      [stats('w1', 3, 1000, '2026-12-05T00:00:00Z'), stats('w2', 1, 24, null), stats('w3', 0, 0, null)],
    );
    expect(orgs.map((o) => o.name)).toEqual(['Acme', 'Beta']);
    // A workspace without a readable storage folder is left out.
    expect(orgs[0].workspaces.map((w) => w.workspace.name)).toEqual(['Finance', 'Sales']);
    expect(orgs[0]).toMatchObject({ files: 4, bytes: 1024 });
    expect(storageTotals(orgs, NOW)).toEqual({
      organizations: 2, workspaces: 3, folders: 6, files: 4, bytes: 1024, active: 1,
    });
  });

  it('asks the server, with the search when there is one', async () => {
    const fetchMock = vi.fn(async () => new Response(JSON.stringify({
      workspaces: [{ id: 'w1', folders: 2, files: 1, bytes: 5, modified: null, rootId: 'f1' }],
      matches: [{ workspaceId: 'w1', folderId: 'f1', path: 'public', name: 'a.csv', size: 5, modified: null }],
    }), { status: 200 }));
    vi.stubGlobal('fetch', fetchMock);
    const o = await fetchStorageOverview('/cube', '  a b ');
    expect((fetchMock.mock.calls[0] as any[])[0]).toBe('/cube/v1/storage/overview?q=a%20b');
    expect(o.workspaces[0]).toEqual({ id: 'w1', folders: 2, files: 1, bytes: 5, modified: null, rootId: 'f1' });
    expect(o.matches[0].path).toBe('public');
    await fetchStorageOverview('/cube');
    expect((fetchMock.mock.calls[1] as any[])[0]).toBe('/cube/v1/storage/overview');
  });
});
