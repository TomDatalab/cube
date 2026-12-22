// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

let current: string | null = null;
let organization: string | null = null;
const chooseWorkspace = vi.fn();
const chooseOrganizationScope = vi.fn();
const sessionFetchJson = vi.fn();
const organizations = vi.fn();

vi.mock('../hooks', () => ({ useIsMounted: () => () => true, useWorkspace: () => current }));
vi.mock('../hooks/workspace', () => ({ useOrganizationScope: () => organization }));
vi.mock('../shared/auth', () => ({
  chooseWorkspace: (...a: any[]) => chooseWorkspace(...a),
  chooseOrganizationScope: (...a: any[]) => chooseOrganizationScope(...a),
  PLATFORM_SCOPE: '_platform',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: (...a: any[]) => sessionFetchJson(...a) }));
vi.mock('../pages/Admin/api', () => ({ adminApi: () => ({ organizations: () => organizations() }) }));

// eslint-disable-next-line import/first
import { WorkspaceSelector } from '../components/Header/WorkspaceSelector';

const WS = [
  { id: 'w1', name: 'Sales', organizationId: 'o1', organizationName: 'Bossa' },
  { id: 'w2', name: 'Ops', organizationId: 'o2', organizationName: 'Acme' },
];

describe('the workspace dropdown of the top bar', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    Element.prototype.scrollIntoView = vi.fn();
    current = 'w1';
    organization = null;
    chooseWorkspace.mockReset();
    chooseOrganizationScope.mockReset();
    sessionFetchJson.mockReset().mockResolvedValue({ workspaces: WS });
    organizations.mockReset().mockResolvedValue([{ id: 'o1', slug: 'bossa', name: 'Bossa' }, { id: 'o2', slug: 'acme', name: 'Acme' }]);
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  const flush = () => act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
  const trigger = () => host.querySelector('[data-testid="workspace-selector"]') as HTMLButtonElement;
  const rows = () => [...document.querySelectorAll('[cmdk-item]')].map((r) => r.textContent);
  const headings = () => [...document.querySelectorAll('[cmdk-group-heading]')].map((h) => h.textContent);

  async function render(isAdmin: boolean) {
    await act(async () => root.render(createElement(WorkspaceSelector, { basePath: '/cube', isAdmin })));
    await flush();
  }

  async function open() {
    await act(async () => {
      trigger().click();
    });
    await flush();
  }

  it('shows the chosen workspace and its organization on the button', async () => {
    await render(false);
    expect(trigger().textContent).toContain('Bossa');
    expect(trigger().textContent).toContain('Sales');
  });

  it('lists the workspaces by organization, without "All workspaces" for other users', async () => {
    await render(false);
    await open();
    expect(headings()).toEqual(['Acme', 'Bossa']);
    expect(rows()).toEqual(['Ops', 'Sales']);
    expect(document.querySelector('[cmdk-item][aria-selected], [cmdk-item][data-current="true"]')).not.toBeNull();
  });

  it('starts each organization with "All workspaces" for an admin, which chooses the organization', async () => {
    await render(true);
    await open();
    expect(rows()).toEqual(['All workspaces', 'Ops', 'All workspaces', 'Sales']);
    const all = [...document.querySelectorAll('[cmdk-item]')][0] as HTMLElement;
    await act(async () => all.click());
    expect(chooseOrganizationScope).toHaveBeenCalledWith('acme');
  });

  it('chooses a workspace', async () => {
    await render(false);
    await open();
    const ops = [...document.querySelectorAll('[cmdk-item]')].find((r) => r.textContent === 'Ops') as HTMLElement;
    await act(async () => ops.click());
    expect(chooseWorkspace).toHaveBeenCalledWith('w2');
  });

  it('names an admin\'s organization scope on the button', async () => {
    current = null;
    organization = 'acme';
    await render(true);
    expect(trigger().textContent).toContain('Acme');
    expect(trigger().textContent).toContain('All workspaces');
  });

  it('forgets a stored workspace that is gone, for a user who sees none', async () => {
    current = 'gone';
    sessionFetchJson.mockImplementation((url: string) => (url.includes('/v1/workspaces?')
      ? Promise.resolve({ workspaces: [] })
      : Promise.reject(new Error('Not found'))));
    await render(false);
    expect(chooseOrganizationScope).toHaveBeenCalledWith(null);
  });

  it('shows only "No workspace found" when a search finds nothing, even for an admin', async () => {
    await render(true);
    await open();
    sessionFetchJson.mockResolvedValue({ workspaces: [] });
    const input = document.querySelector('[cmdk-input]') as HTMLInputElement;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      set.call(input, 'zzz');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 400));
    });
    expect(headings()).toEqual([]);
    expect(document.body.textContent).toContain('No workspace found');
  });

  it('names the workspace chosen without a reload on the button', async () => {
    await render(false);
    current = 'w2';
    await render(false);
    expect(trigger().textContent).toContain('Ops');
    expect(trigger().textContent).not.toContain('Sales');
  });
});
