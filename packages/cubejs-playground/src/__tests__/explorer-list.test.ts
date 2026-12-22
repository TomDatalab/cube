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
}));

let scope: { workspace: string | null; organizationId: string | null } = { workspace: null, organizationId: null };
vi.mock('../hooks/scope', () => ({ useScope: () => scope }));

// eslint-disable-next-line import/first
import { byOrganization, DashboardsPage } from '../pages/Explorer/DashboardsPage';

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);
const WS = [
  { id: 'w2', name: 'Sales', organizationId: 'o1', organizationName: 'Bossa' },
  { id: 'w1', name: 'Marketing', organizationId: 'o1', organizationName: 'Bossa' },
  { id: 'w3', name: 'Ops', organizationId: 'o2', organizationName: 'Acme' },
];

describe('byOrganization', () => {
  it('groups workspaces by organization, both sorted by name', () => {
    expect(byOrganization(WS).map((o) => [o.name, o.workspaces.map((w) => w.name)])).toEqual([
      ['Acme', ['Ops']],
      ['Bossa', ['Marketing', 'Sales']],
    ]);
  });
});

describe('DashboardsPage', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: false, media: query, addListener: vi.fn(), removeListener: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(),
    })) as any;
    sessionFetchJson.mockResolvedValue({ workspaces: WS });
    vi.stubGlobal('fetch', vi.fn((url: string) => {
      if (url === '/cube/v1/workspaces/w1/objects?type=dashboard') {
        return answer(200, { canWrite: true, objects: [{ id: 'd1', workspaceId: 'w1', name: 'Funnel', version: 1, updatedBy: 'ana' }] });
      }
      if (url === '/cube/v1/workspaces/w3/objects?type=dashboard') return answer(200, { canWrite: false, objects: [] });
      return answer(404, { error: 'no' });
    }));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  const flush = () => act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
  const titled = (text: string) => Array.from(host.querySelectorAll('.schema-tree-title')).find((t) => t.querySelector('.schema-tree-label')?.textContent === text) as HTMLElement;

  async function render() {
    await act(async () => {
      root.render(createElement(MemoryRouter, { initialEntries: ['/explorer/dashboards'] },
        createElement(Route, { path: '/explorer/dashboards/:id?', component: DashboardsPage })));
    });
    await flush();
  }

  it('shows only the workspace chosen in the top bar, opened', async () => {
    scope = { workspace: 'w1', organizationId: null };
    try {
      await render();
      expect(titled('Acme')).toBeFalsy();
      expect(titled('Sales')).toBeFalsy();
      expect(titled('Marketing')).toBeTruthy();
      expect(host.querySelector('[data-testid="dashboard-list"]')?.textContent).toContain('Dashboards of Bossa / Marketing (1)');
    } finally {
      scope = { workspace: null, organizationId: null };
    }
  });

  it('shows every workspace of the organization chosen as "All workspaces"', async () => {
    scope = { workspace: null, organizationId: 'o2' };
    try {
      await render();
      expect(titled('Bossa')).toBeFalsy();
      expect(titled('Acme')).toBeTruthy();
    } finally {
      scope = { workspace: null, organizationId: null };
    }
  });

  it('draws the Data Model tree: organizations, then workspaces', async () => {
    await render();
    expect(sessionFetchJson).toHaveBeenCalledWith('/cube/v1/workspaces?limit=200&offset=0');
    expect(host.querySelector('.schema-sidebar')).not.toBeNull();
    expect(titled('Acme')).toBeTruthy();
    expect(titled('Bossa')).toBeTruthy();
  });

  it('lists a workspace\'s dashboards on the right, New dashboard only where the role writes', async () => {
    sessionFetchJson.mockResolvedValue({ workspaces: WS.slice(0, 2) });
    await render();
    // One organization opens at once.
    await act(async () => titled('Marketing').click());
    await flush();
    const list = host.querySelector('[data-testid="dashboard-list"]')!;
    expect(list.textContent).toContain('Dashboards of Bossa / Marketing (1)');
    expect(list.textContent).toContain('Funnel');
    expect((host.querySelector('[data-testid="new-in-w1"]') as HTMLButtonElement).disabled).toBe(false);
  });

  it('keeps New dashboard off for a viewer', async () => {
    sessionFetchJson.mockResolvedValue({ workspaces: [WS[2]] });
    await render();
    await act(async () => titled('Ops').click());
    await flush();
    expect((host.querySelector('[data-testid="new-in-w3"]') as HTMLButtonElement).disabled).toBe(true);
    expect(host.textContent).toContain('No dashboards yet.');
  });

  it('imports an XML export as a new dashboard of the selected workspace', async () => {
    sessionFetchJson.mockResolvedValue({ workspaces: WS.slice(0, 2) });
    const posted: any[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init: any = {}) => {
      if (url === '/cube/v1/workspaces/w1/objects' && init.method === 'POST') {
        posted.push(JSON.parse(init.body));
        return answer(201, { id: 'd9', workspaceId: 'w1', name: 'From XML', version: 1 });
      }
      if (url === '/cube/v1/workspaces/w1/objects?type=dashboard') return answer(200, { canWrite: true, objects: [] });
      if (url === '/cube/v1/objects/d9') return answer(200, { id: 'd9', workspaceId: 'w1', type: 'dashboard', name: 'From XML', version: 1, encoding: 'utf8', content: '{"charts":[]}', canWrite: true });
      return answer(200, { cubes: [] });
    }));
    await render();
    await act(async () => titled('Marketing').click());
    await flush();
    const xml = '<?xml version="1.0"?><dashboard name="From XML"><settings sync="true"/><visuals><visual id="t" type="text" x="0" y="0" w="4" h="3"><title>T</title><text fontSize="20">Hi</text></visual></visuals></dashboard>';
    const input = host.querySelector('[data-testid="import-file"]') as HTMLInputElement;
    await act(async () => {
      Object.defineProperty(input, 'files', { value: [new File([xml], 'd.xml', { type: 'application/xml' })], configurable: true });
      input.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await flush();
    await flush();
    expect(posted).toHaveLength(1);
    expect(posted[0].name).toBe('From XML');
    const content = JSON.parse(posted[0].content);
    expect(content.charts[0]).toMatchObject({ visual: 'text', element: { text: 'Hi', fontSize: 20 } });
  });
});
