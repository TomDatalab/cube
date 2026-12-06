import { afterEach, describe, expect, it, vi } from 'vitest';

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: vi.fn() }));

// eslint-disable-next-line import/first
import {
  createDashboard, createFolder, DashboardSummary, deleteFolder, Folder, listDashboards, listFolders, moveDashboard, updateFolder,
} from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import {
  buildFolderTree, canDropDashboard, dashboardMenu, folderMenu, folderPaths, folderTrail, levelOf, moveTargets, TreeItem,
  workspaceMenu,
} from '../pages/Explorer/folderTree';

const folder = (id: string, name: string, parentId: string | null = null, extra: Partial<Folder> = {}): Folder => ({
  id, workspaceId: 'w1', parentId, name, restricted: false, canWrite: true, canManage: false, ...extra,
});
const dash = (id: string, name: string, folderId: string | null = null, canWrite = true): DashboardSummary => ({
  id, workspaceId: 'w1', folderId, name, version: 1, canWrite,
});

// The tree as nested names: folders as [name, children], dashboards as names.
const shape = (items: TreeItem[]): any[] => items.map((it) => (
  it.kind === 'folder' ? [it.folder.name, shape(it.children)] : it.dashboard.name
));

const answer = (status: number, body: any = null) => Promise.resolve({
  status, ok: status < 400, json: () => (body == null ? Promise.reject(new Error('empty')) : Promise.resolve(body)),
} as any);

describe('buildFolderTree', () => {
  it('nests folders, alphabetically, with the root dashboards after the folders', () => {
    const tree = buildFolderTree(
      [folder('f2', 'sales'), folder('f1', 'Finance'), folder('f3', 'EU', 'f2'), folder('f4', 'Americas', 'f2')],
      [dash('d1', 'Zeta'), dash('d2', 'alpha'), dash('d3', 'Revenue', 'f2'), dash('d4', 'Berlin', 'f3')],
    );
    expect(shape(tree)).toEqual([
      ['Finance', []],
      ['sales', [['Americas', []], ['EU', ['Berlin']], 'Revenue']],
      'alpha',
      'Zeta',
    ]);
  });

  it('puts a folder whose parent the caller cannot read at the top level', () => {
    // f0 (restricted) is not listed; its open subfolder f1 is.
    const tree = buildFolderTree([folder('f1', 'Visible', 'f0'), folder('f2', 'Other')], [dash('d1', 'In visible', 'f1')]);
    expect(shape(tree)).toEqual([['Other', []], ['Visible', ['In visible']]]);
  });

  it('puts a dashboard whose folder is not listed at the top level', () => {
    expect(shape(buildFolderTree([], [dash('d1', 'Lost', 'gone'), dash('d2', 'Root')]))).toEqual(['Lost', 'Root']);
  });

  it('survives a parent cycle without losing a folder', () => {
    const tree = buildFolderTree([folder('a', 'A', 'b'), folder('b', 'B', 'a'), folder('s', 'Self', 's')], []);
    expect(shape(tree)).toEqual([['A', [['B', []]]], ['Self', []]]);
  });

  it('is empty for an empty workspace', () => {
    expect(buildFolderTree([], [])).toEqual([]);
  });
});

describe('folder paths and move targets', () => {
  const folders = [
    folder('f1', 'Sales'), folder('f2', 'EU', 'f1'), folder('f3', 'Locked', null, { canWrite: false }), folder('f4', 'Orphan', 'hidden'),
  ];

  it('names each folder by its path from the top', () => {
    expect(Object.fromEntries(folderPaths(folders))).toEqual({
      f1: 'Sales', f2: 'Sales / EU', f3: 'Locked', f4: 'Orphan',
    });
  });

  it('offers the root (with workspace write) and the folders the caller writes, not where it is', () => {
    expect(moveTargets(folders, dash('d', 'D', 'f2'), true)).toEqual([
      { folderId: null, label: 'Workspace root' },
      { folderId: 'f4', label: 'Orphan' },
      { folderId: 'f1', label: 'Sales' },
    ]);
    // At the root already, and no write on the workspace: no root entry.
    expect(moveTargets(folders, dash('d', 'D'), false).map((t) => t.folderId)).toEqual(['f4', 'f1', 'f2']);
    expect(moveTargets(folders, dash('d', 'D', 'f1'), false).map((t) => t.folderId)).toEqual(['f4', 'f2']);
  });
});

describe('context menu items by permission', () => {
  const actions = (items: { action: string }[]) => items.map((i) => i.action);

  it('workspace: New dashboard, New folder and Import with write_objects; nothing without', () => {
    expect(actions(workspaceMenu(true))).toEqual(['newDashboard', 'newFolder', 'import']);
    expect(workspaceMenu(false)).toEqual([]);
  });

  it('folder: write creates in it and renames it; manage restricts it, edits its access, deletes it', () => {
    expect(folderMenu({ canWrite: false, canManage: false, restricted: false }, true)).toEqual([]);
    expect(actions(folderMenu({ canWrite: true, canManage: false, restricted: false }, true)))
      .toEqual(['newDashboardHere', 'newSubfolder', 'rename']);
    expect(actions(folderMenu({ canWrite: true, canManage: true, restricted: false }, true)))
      .toEqual(['newDashboardHere', 'newSubfolder', 'rename', 'restrict', 'access', 'deleteFolder']);
    // A restricted folder offers to open it instead.
    const restricted = folderMenu({ canWrite: true, canManage: true, restricted: true }, true);
    expect(actions(restricted)).toContain('unrestrict');
    expect(actions(restricted)).not.toContain('restrict');
    expect(restricted.find((i) => i.action === 'unrestrict')?.label).toBe('Open access');
  });

  it('folder: Delete is there but off while the folder holds something', () => {
    const del = folderMenu({ canWrite: true, canManage: true, restricted: false }, false).find((i) => i.action === 'deleteFolder');
    expect(del).toMatchObject({ disabled: true, destructive: true });
    expect(folderMenu({ canWrite: true, canManage: true, restricted: false }, true).find((i) => i.action === 'deleteFolder')?.disabled).toBeFalsy();
  });

  it('dashboard: Open always; Move to… with write on it and somewhere to go', () => {
    expect(actions(dashboardMenu(false, true))).toEqual(['open']);
    expect(actions(dashboardMenu(true, false))).toEqual(['open']);
    expect(actions(dashboardMenu(true, true))).toEqual(['open', 'move']);
  });
});

describe('folder API client', () => {
  afterEach(() => vi.unstubAllGlobals());

  it('lists folders and dashboards with their folder and per-dashboard canWrite', async () => {
    const fetchMock = vi.fn((url: string) => (url.endsWith('/folders')
      ? answer(200, {
        folders: [{
          id: 'f1', workspaceId: 'w1', parentId: null, name: 'Sales', restricted: true, canWrite: true, canManage: false, createdAt: 't', createdBy: 'ana',
        }],
      })
      : answer(200, {
        canWrite: false,
        objects: [
          { id: 'd1', workspaceId: 'w1', name: 'B', version: 1, folderId: 'f1', canWrite: true },
          { id: 'd2', workspaceId: 'w1', name: 'A', version: 1 },
        ],
      })));
    vi.stubGlobal('fetch', fetchMock);
    expect(await listFolders('/cube/', 'w 1')).toEqual([{
      id: 'f1', workspaceId: 'w1', parentId: null, name: 'Sales', restricted: true, canWrite: true, canManage: false, createdAt: 't', createdBy: 'ana',
    }]);
    expect(fetchMock.mock.calls[0][0]).toBe('/cube/v1/workspaces/w%201/folders');
    await listFolders('/cube', 'w1', 'form');
    expect(fetchMock.mock.calls[1][0]).toBe('/cube/v1/workspaces/w1/folders?kind=form');
    fetchMock.mockClear();
    const { dashboards, canWrite } = await listDashboards('/cube', 'w1');
    expect(canWrite).toBe(false);
    expect(dashboards.map((d) => [d.id, d.folderId, d.canWrite])).toEqual([['d2', null, false], ['d1', 'f1', true]]);
  });

  it('creates, renames, restricts and deletes folders on the spec\'s paths', async () => {
    const calls: [string, string, any][] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init: any) => {
      calls.push([init.method, url, init.body ? JSON.parse(init.body) : undefined]);
      if (init.method === 'POST') return answer(201, { id: 'f2', workspaceId: 'w1', parentId: 'f1', name: 'EU' });
      if (init.method === 'PATCH') return answer(200, { id: 'f2', workspaceId: 'w1', name: 'Europe', restricted: true });
      return answer(204);
    }));
    expect((await createFolder('/cube', 'w1', { name: ' EU ', parentId: 'f1' })).parentId).toBe('f1');
    await createFolder('/cube', 'w1', { name: 'Top' });
    await createFolder('/cube', 'w1', { name: 'Forms', kind: 'form' });
    await updateFolder('/cube', 'f2', { name: ' Europe ' });
    await updateFolder('/cube', 'f2', { restricted: true });
    await deleteFolder('/cube', 'f/2');
    expect(calls).toEqual([
      ['POST', '/cube/v1/workspaces/w1/folders', { name: 'EU', parentId: 'f1' }],
      ['POST', '/cube/v1/workspaces/w1/folders', { name: 'Top' }],
      ['POST', '/cube/v1/workspaces/w1/folders', { name: 'Forms', kind: 'form' }],
      ['PATCH', '/cube/v1/folders/f2', { name: 'Europe' }],
      ['PATCH', '/cube/v1/folders/f2', { restricted: true }],
      ['DELETE', '/cube/v1/folders/f%2F2', undefined],
    ]);
  });

  it('surfaces the server\'s message, e.g. a folder that is not empty', async () => {
    vi.stubGlobal('fetch', vi.fn(() => answer(409, { error: 'A pasta não está vazia' })));
    await expect(deleteFolder('/cube', 'f1')).rejects.toThrow('A pasta não está vazia');
  });

  it('creates a dashboard in a folder and moves one to the root', async () => {
    const calls: [string, string, any][] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init: any) => {
      calls.push([init.method, url, JSON.parse(init.body)]);
      return init.method === 'POST'
        ? answer(201, { id: 'd1', workspaceId: 'w1', name: 'N', version: 1, folderId: 'f1' })
        : answer(200, { id: 'd1', workspaceId: 'w1', name: 'N', version: 1, folderId: null });
    }));
    expect((await createDashboard('/cube', 'w1', 'N', undefined, 'f1')).folderId).toBe('f1');
    expect((await moveDashboard('/cube', 'd1', null)).folderId).toBeNull();
    expect(calls[0][2]).toMatchObject({ type: 'dashboard', name: 'N', folderId: 'f1' });
    expect(calls[1]).toEqual(['PUT', '/cube/v1/objects/d1/folder', { folderId: null }]);
    // At the root, no folderId goes out.
    await createDashboard('/cube', 'w1', 'R');
    expect(calls[2][2]).not.toHaveProperty('folderId');
  });
});

describe('dragging dashboards', () => {
  const folders = [folder('f', 'Finance'), folder('q', 'Quarterly', 'f'), folder('m', 'Marketing', null, { canWrite: false })];

  it('drops a dashboard into a folder it can write, not where it already is', () => {
    expect(canDropDashboard(dash('d', 'Board'), 'f', folders, true)).toBe(true);
    expect(canDropDashboard(dash('d', 'Board', 'f'), 'f', folders, true)).toBe(false);
    expect(canDropDashboard(dash('d', 'Board'), 'm', folders, true)).toBe(false);
    expect(canDropDashboard(dash('d', 'Board'), 'gone', folders, true)).toBe(false);
  });

  it('drops into the root only with write on the workspace, and only a dashboard it can write', () => {
    expect(canDropDashboard(dash('d', 'Board', 'f'), null, folders, true)).toBe(true);
    expect(canDropDashboard(dash('d', 'Board', 'f'), null, folders, false)).toBe(false);
    expect(canDropDashboard(dash('d', 'Board'), null, folders, true)).toBe(false);
    expect(canDropDashboard(dash('d', 'Board', null, false), 'f', folders, true)).toBe(false);
  });

  it('lists one level of the panel: its folders, then its dashboards', () => {
    const tree = buildFolderTree(folders, [dash('a', 'Loose'), dash('b', 'Q3', 'q'), dash('c', 'Rev', 'f')]);
    expect(shape(levelOf(tree, null))).toEqual([['Finance', [['Quarterly', ['Q3']], 'Rev']], ['Marketing', []], 'Loose']);
    expect(shape(levelOf(tree, 'f'))).toEqual([['Quarterly', ['Q3']], 'Rev']);
    expect(shape(levelOf(tree, 'q'))).toEqual(['Q3']);
    // A folder the caller no longer reads: the root.
    expect(shape(levelOf(tree, 'gone'))).toEqual(shape(levelOf(tree, null)));
  });

  it('walks the trail from the root to a folder', () => {
    expect(folderTrail(folders, 'q').map((f) => f.name)).toEqual(['Finance', 'Quarterly']);
    expect(folderTrail(folders, null)).toEqual([]);
    // A parent the caller cannot read is left out.
    expect(folderTrail([folder('q', 'Quarterly', 'hidden')], 'q').map((f) => f.name)).toEqual(['Quarterly']);
  });
});
