// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter, Route } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const sessionFetchJson = vi.fn();
vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: (...a: any[]) => sessionFetchJson(...a) }));
vi.mock('../hooks', () => ({
  usePlaygroundContext: () => ({ basePath: '/cube' }),
  useRbac: () => ({ session: { token: 't', user: { id: 'u' } } }),
  useIsMounted: () => () => true,
}));

vi.mock('../hooks/scope', () => ({ useScope: () => ({ workspace: null, organizationId: null }) }));

// eslint-disable-next-line import/first
import { DashboardsPage } from '../pages/Explorer/DashboardsPage';
// eslint-disable-next-line import/first
import { clearPreviewCache } from '../pages/Explorer/dashboardPreview';

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);
const WS = [{ id: 'w1', name: 'Marketing', organizationId: 'o1', organizationName: 'Bossa' }];
const FOLDERS = [
  // Managed: every folder item.
  {
    id: 'f1', workspaceId: 'w1', parentId: null, name: 'Sales', restricted: true, canWrite: true, canManage: true,
  },
  // Written, not managed.
  {
    id: 'f2', workspaceId: 'w1', parentId: 'f1', name: 'EU', restricted: false, canWrite: true, canManage: false,
  },
  // Read only; its parent is not readable, so it shows at the top.
  {
    id: 'f3', workspaceId: 'w1', parentId: 'hidden', name: 'Shared', restricted: false, canWrite: false, canManage: false,
  },
];

describe('DashboardsPage folders', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let calls: [string, string, any][];

  beforeEach(() => {
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: false, media: query, addListener: vi.fn(), removeListener: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(),
    })) as any;
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    sessionFetchJson.mockResolvedValue({ workspaces: WS });
    calls = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init: any = {}) => {
      calls.push([init.method ?? 'GET', url, init.body ? JSON.parse(init.body) : undefined]);
      if (url === '/cube/v1/workspaces/w1/objects?type=dashboard') {
        return answer(200, {
          canWrite: true,
          objects: [
            {
              id: 'd1', workspaceId: 'w1', name: 'Funnel', version: 1, folderId: 'f2', canWrite: true,
            },
            {
              id: 'd2', workspaceId: 'w1', name: 'Read me', version: 1, folderId: 'f3', canWrite: false,
            },
            {
              id: 'd3', workspaceId: 'w1', name: 'Overview', version: 1, folderId: null, canWrite: true,
            },
          ],
        });
      }
      if (url === '/cube/v1/workspaces/w1/folders?kind=dashboard') return answer(200, { folders: FOLDERS });
      if (url === '/cube/v1/objects/d3' && (init.method ?? 'GET') === 'GET') {
        return answer(200, {
          id: 'd3', workspaceId: 'w1', type: 'dashboard', name: 'Overview', version: 1, folderId: null, canWrite: true, encoding: 'utf8',
          content: JSON.stringify({ schema: 2, charts: [
            { id: 'c1', visual: 'line', title: 'Trend', layout: { x: 0, y: 0, w: 8, h: 8 }, cube: 'Orders', wells: {} },
            { id: 'c2', visual: 'donut', title: 'Mix', layout: { x: 8, y: 0, w: 4, h: 8 }, cube: 'Orders', wells: {} },
          ] }),
        });
      }
      const moved = url.match(/^\/cube\/v1\/objects\/(\w+)\/folder$/);
      if (moved && init.method === 'PUT') {
        return answer(200, {
          id: moved[1], workspaceId: 'w1', name: 'x', version: 1, folderId: JSON.parse(init.body).folderId,
        });
      }
      if (url === '/cube/v1/folders/f1' && init.method === 'PATCH') return answer(200, { ...FOLDERS[0], restricted: false });
      return answer(404, { error: 'no' });
    }));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    window.localStorage.clear();
    clearPreviewCache();
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  const flush = () => act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
  const titled = (text: string) => Array.from(host.querySelectorAll('.schema-tree-title'))
    .find((t) => t.querySelector('.schema-tree-label')?.textContent === text) as HTMLElement;
  const labels = (el: Element) => Array.from(el.querySelectorAll('.schema-tree-title')).map((t) => t.querySelector('.schema-tree-label')?.textContent);
  const menuItems = () => Array.from(document.querySelectorAll('[data-slot="dropdown-menu-item"]')).map((i) => i.textContent);

  async function rightClick(el: HTMLElement) {
    await act(async () => {
      el.dispatchEvent(new MouseEvent('contextmenu', {
        bubbles: true, cancelable: true, clientX: 10, clientY: 10,
      }));
    });
    await flush();
  }

  async function openWorkspace() {
    await act(async () => {
      root.render(createElement(MemoryRouter, { initialEntries: ['/explorer/dashboards'] },
        createElement(Route, { path: '/explorer/dashboards/:id?', component: DashboardsPage })));
    });
    await flush();
    await act(async () => titled('Marketing').click());
    await flush();
    // Open the workspace and its folders in the tree.
    for (const name of ['Marketing', 'Sales', 'EU', 'Shared']) {
      const switcher = titled(name)?.closest('.ant-tree-treenode')?.querySelector('.ant-tree-switcher_close') as HTMLElement | null;
      if (switcher) {
        await act(async () => switcher.click());
        await flush();
      }
    }
  }

  it('draws folders first (alphabetically, a lock on restricted), orphans at the top, root dashboards last', async () => {
    await openWorkspace();
    const tree = host.querySelector('.schema-sidebar')!;
    expect(labels(tree)).toEqual(['Bossa', 'Marketing', 'Sales', 'EU', 'Funnel', 'Shared', 'Read me', 'Overview']);
    expect(titled('Sales').querySelector('[data-testid="folder-restricted"]')).not.toBeNull();
    expect(titled('EU').querySelector('[data-testid="folder-restricted"]')).toBeNull();
  });

  it('shows on each folder only the items its permissions allow', async () => {
    await openWorkspace();
    await rightClick(titled('Sales'));
    expect(menuItems()).toEqual(['New dashboard here', 'New subfolder', 'Rename…', 'Open access', 'Access…', 'Delete']);
    // Sales holds EU: Delete is off.
    expect(document.querySelector('[data-testid="menu-deleteFolder"]')?.getAttribute('data-disabled')).not.toBeNull();

    await act(async () => {
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }));
    });
    await flush();
    await rightClick(titled('EU'));
    expect(menuItems()).toEqual(['New dashboard here', 'New subfolder', 'Rename…']);
  });

  it('tells a read-only folder there is nothing to do, and offers dashboards Open (and Move with write)', async () => {
    await openWorkspace();
    await rightClick(titled('Shared'));
    expect(menuItems()).toEqual(['Your role only reads here']);
    await rightClick(titled('Read me'));
    expect(menuItems()).toEqual(['Open']);
    await rightClick(titled('Funnel'));
    expect(menuItems()).toEqual(['Open', 'Move to…']);
  });

  it('offers the workspace New dashboard, New folder and Import', async () => {
    await openWorkspace();
    await rightClick(titled('Marketing'));
    expect(menuItems()).toEqual(['New dashboard', 'New folder', 'Import XML…']);
  });

  it('opens a restricted folder through PATCH restricted=false', async () => {
    await openWorkspace();
    await rightClick(titled('Sales'));
    const item = document.querySelector('[data-testid="menu-unrestrict"]') as HTMLElement;
    await act(async () => {
      item.click();
    });
    await flush();
    expect(calls).toContainEqual(['PATCH', '/cube/v1/folders/f1', { restricted: false }]);
  });

  it('opens the menu from the keyboard with Shift+F10', async () => {
    await openWorkspace();
    const box = host.querySelector('.ant-tree')!.parentElement!;
    // The selected workspace is the row without an arrow-key row.
    await act(async () => {
      box.dispatchEvent(new KeyboardEvent('keydown', { key: 'F10', shiftKey: true, bubbles: true }));
    });
    await flush();
    expect(menuItems()).toEqual(['New dashboard', 'New folder', 'Import XML…']);
  });

  // The right panel: one level, folders then dashboards; drag a dashboard onto a folder.
  const panel = () => host.querySelector('[data-testid="dashboard-list"]') as HTMLElement;
  const rows = () => Array.from(panel().querySelectorAll('[data-slot="folder-list-item"], [data-slot="dashboard-list-item"]'))
    .map((r) => r.querySelector('.tw\\:truncate')?.textContent);
  const row = (text: string) => Array.from(panel().querySelectorAll('[data-slot="folder-list-item"], [data-slot="dashboard-list-item"]'))
    .find((r) => r.querySelector('.tw\\:truncate')?.textContent === text) as HTMLElement;
  const drag = async (type: string, el: HTMLElement) => {
    const e = new Event(type, { bubbles: true, cancelable: true });
    (e as any).dataTransfer = { setData: () => undefined, dropEffect: '', effectAllowed: '' };
    await act(async () => { el.dispatchEvent(e); });
  };

  it('lists the workspace root in the panel: its folders, then its loose dashboards', async () => {
    await openWorkspace();
    expect(rows()).toEqual(['Sales', 'Shared', 'Overview']);
  });

  it('opens a folder in the panel and goes back up through the trail', async () => {
    await openWorkspace();
    await act(async () => row('Sales').click());
    expect(rows()).toEqual(['EU']);
    const trail = Array.from(panel().querySelectorAll('[data-testid="folder-trail-step"]'));
    expect(trail.map((t) => t.textContent)).toEqual(['Marketing', 'Sales']);
    await act(async () => (trail[0] as HTMLElement).click());
    expect(rows()).toEqual(['Sales', 'Shared', 'Overview']);
  });

  it('moves a loose dashboard by dragging it onto a folder in the panel', async () => {
    await openWorkspace();
    const overview = row('Overview');
    expect(overview.getAttribute('draggable')).toBe('true');
    await drag('dragstart', overview);
    await drag('dragover', row('Sales'));
    await drag('drop', row('Sales'));
    await flush();
    expect(calls).toContainEqual(['PUT', '/cube/v1/objects/d3/folder', { folderId: 'f1' }]);
  });

  it('does not drop onto a folder the caller cannot write, nor drag a read-only dashboard', async () => {
    await openWorkspace();
    await drag('dragstart', row('Overview'));
    await drag('dragover', row('Shared'));
    await drag('drop', row('Shared'));
    await flush();
    expect(calls.some(([m]) => m === 'PUT')).toBe(false);
    await act(async () => row('Shared').click());
    expect(row('Read me').getAttribute('draggable')).toBe('false');
  });

  it('drags a dashboard out of a folder onto the trail, back to the root', async () => {
    await openWorkspace();
    await act(async () => row('Sales').click());
    await act(async () => row('EU').click());
    const funnel = row('Funnel');
    const rootStep = panel().querySelector('[data-testid="folder-trail-step"]') as HTMLElement;
    await drag('dragstart', funnel);
    await drag('dragover', rootStep);
    await drag('drop', rootStep);
    await flush();
    expect(calls).toContainEqual(['PUT', '/cube/v1/objects/d1/folder', { folderId: null }]);
  });

  it('moves a dashboard by dragging it in the tree, onto a folder or its workspace', async () => {
    await openWorkspace();
    await drag('dragstart', titled('Overview'));
    await drag('dragover', titled('Sales'));
    await drag('drop', titled('Sales'));
    await flush();
    expect(calls).toContainEqual(['PUT', '/cube/v1/objects/d3/folder', { folderId: 'f1' }]);
    await drag('dragstart', titled('Funnel'));
    await drag('dragover', titled('Marketing'));
    await drag('drop', titled('Marketing'));
    await flush();
    expect(calls).toContainEqual(['PUT', '/cube/v1/objects/d1/folder', { folderId: null }]);
  });

  it('drags from the panel onto a folder in the tree', async () => {
    await openWorkspace();
    await drag('dragstart', row('Overview'));
    await drag('dragover', titled('EU'));
    await drag('drop', titled('EU'));
    await flush();
    expect(calls).toContainEqual(['PUT', '/cube/v1/objects/d3/folder', { folderId: 'f2' }]);
  });

  // The panel's views: like a file manager's, remembered, and every one still opens and drags.
  async function pickView(mode: string) {
    const trigger = host.querySelector('[data-testid="view-menu"]') as HTMLElement;
    await act(async () => {
      trigger.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', bubbles: true }));
    });
    await flush();
    const item = document.querySelector(`[data-testid="view-${mode}"]`) as HTMLElement;
    await act(async () => item.click());
    await flush();
  }
  const viewOf = () => panel().querySelector('[data-view]')?.getAttribute('data-view');

  it('switches the panel view from the View menu and remembers it', async () => {
    await openWorkspace();
    expect(viewOf()).toBe('details');
    await pickView('tiles');
    expect(viewOf()).toBe('tiles');
    expect(rows()).toEqual(['Sales', 'Shared', 'Overview']);
    expect(window.localStorage.getItem('cubePlayground.dashboardsView')).toBe('tiles');
    await pickView('extraLarge');
    expect(viewOf()).toBe('extraLarge');
  });

  it('sorts the details by a column, folders staying first', async () => {
    await openWorkspace();
    await act(async () => (panel().querySelector('[data-testid="sort-name"]') as HTMLElement).click());
    expect(rows()).toEqual(['Shared', 'Sales', 'Overview']);
    expect(panel().querySelector('[aria-sort="descending"]')).not.toBeNull();
  });

  it('opens and drags in an icon view too', async () => {
    window.localStorage.setItem('cubePlayground.dashboardsView', 'large');
    await openWorkspace();
    expect(viewOf()).toBe('large');
    await drag('dragstart', row('Overview'));
    await drag('dragover', row('Sales'));
    await drag('drop', row('Sales'));
    await flush();
    expect(calls).toContainEqual(['PUT', '/cube/v1/objects/d3/folder', { folderId: 'f1' }]);
    await act(async () => row('Sales').click());
    expect(rows()).toEqual(['EU']);
  });

  it('shows the real thumbnail of a dashboard in the icon views, and fetches none in details', async () => {
    await openWorkspace();
    expect(calls.some(([, url]) => url === '/cube/v1/objects/d3')).toBe(false);
    await pickView('large');
    await flush();
    const thumb = row('Overview').querySelector('[data-icon="dashboard-thumbnail"]');
    expect(thumb?.getAttribute('data-charts')).toBe('2');
    expect(Array.from(thumb!.querySelectorAll('[data-visual]')).map((g) => g.getAttribute('data-visual'))).toEqual(['line', 'donut']);
  });
});
