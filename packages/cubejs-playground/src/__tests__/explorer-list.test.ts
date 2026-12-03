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
    sessionFetchJson.mockResolvedValue({ workspaces: WS });
    vi.stubGlobal('fetch', vi.fn((url: string) => {
      if (url === '/cube/v1/workspaces/w1/objects?type=dashboard') {
        return answer(200, { canWrite: true, objects: [{ id: 'd1', workspaceId: 'w1', name: 'Funnel', version: 1 }] });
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
  const click = (testid: string) => act(async () => (host.querySelector(`[data-testid="${testid}"]`) as HTMLElement).click());

  it('lists organizations, then a workspace\'s dashboards, with + only where the role writes', async () => {
    await act(async () => {
      root.render(createElement(MemoryRouter, { initialEntries: ['/explorer/dashboards'] },
        createElement(Route, { path: '/explorer/dashboards/:id?', component: DashboardsPage })));
    });
    await flush();
    expect(sessionFetchJson).toHaveBeenCalledWith('/cube/v1/workspaces?limit=200&offset=0');

    await click('org-o1');
    await click('ws-w1');
    await flush();
    expect(host.querySelector('[data-testid="dashboard-d1"]')?.textContent).toBe('Funnel');
    expect(host.querySelector('[data-testid="new-in-w1"]')).not.toBeNull();

    await click('org-o2');
    await click('ws-w3');
    await flush();
    expect(host.querySelector('[data-testid="new-in-w3"]')).toBeNull();
    expect(host.textContent).toContain('No dashboards yet.');
  });
});
