// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter, Route } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import type { Rbac } from '../hooks/rbac';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

let rbac: Rbac;
vi.mock('../hooks', () => ({ useRbac: () => rbac }));

// eslint-disable-next-line import/first
import { pageFor, pageTrail, Sidebar } from '../components/Sidebar/Sidebar';

const ADMIN = { enabled: true, isAdmin: true, canModel: true, session: { token: 't', user: { id: 'a', platformAdmin: true } } } as any;
const USER = { enabled: true, isAdmin: false, session: { token: 't', user: { id: 'u' } } } as any;
const NO_RBAC = { enabled: false, isAdmin: true, canModel: true, session: null } as Rbac;

describe('Sidebar', () => {
  let root: ReturnType<typeof createRoot>;
  let host: HTMLElement;

  let at: string;
  function render(pathname = '/api') {
    act(() => root.render(
      createElement(MemoryRouter, { initialEntries: [pathname] },
        createElement(Sidebar, { pathname }),
        createElement(Route, { path: '*', render: ({ location }: any) => { at = location.pathname; return null; } }))
    ));
  }

  const labels = () => [...host.querySelectorAll('nav a')].map((a) => a.getAttribute('title'));
  const toggle = () => host.querySelector('[data-testid="sidebar-toggle"]') as HTMLButtonElement;

  beforeEach(() => {
    window.localStorage.clear();
    // a laptop
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: false,
      media: query,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    })) as any;
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  const group = () => host.querySelector('[data-testid="nav-group-admin"]') as HTMLButtonElement | null;

  const engineering = () => host.querySelector('[data-testid="nav-group-data-engineering"]') as HTMLButtonElement | null;
  const engineeringLinks = () => [...host.querySelectorAll('#nav-group-data-engineering a')].map((a) => a.getAttribute('title'));

  it('shows Data Source and Data Model, and nothing of the admin, to an organization owner', () => {
    rbac = { enabled: true, isAdmin: false, canModel: true, session: { token: 't', user: { id: 'u' } } } as any;
    render();
    act(() => engineering()!.click());
    // Data sources of its own organizations (the server keeps the others out).
    expect(labels()).toContain('Data Source');
    expect(labels()).toContain('Data Model');
    expect(labels()).not.toContain('Server Monitor');
    expect(group()).toBeNull();
  });

  it('keeps Data Source from a member who owns no organization', () => {
    rbac = { ...USER, canModel: false };
    render();
    if (engineering()) act(() => engineering()!.click());
    expect(labels()).not.toContain('Data Source');
  });

  it('lists every page for a platform admin, with no Administration section (it is in Settings)', () => {
    rbac = ADMIN;
    render();

    expect(labels()).toEqual(['Server Monitor']);
    expect(host.textContent).not.toContain('Administration');
    expect(group()).toBeNull();
    expect(host.querySelector('a[href^="/settings"]')).toBeNull();
    expect(host.querySelector('a[href="/api"]')).toBeNull();
  });

  it('puts Data Model and Data Source under the Data Engineering section, closed', () => {
    rbac = ADMIN;
    render();

    expect(engineering()?.textContent).toBe('Data Engineering');
    expect(engineering()?.getAttribute('aria-expanded')).toBe('false');
    act(() => engineering()!.click());
    expect(engineeringLinks()).toEqual(['Data Source', 'Data Model', 'Data Pipelines']);
    expect([...host.querySelectorAll('#nav-group-data-engineering a')].map((a) => a.getAttribute('href')))
      .toEqual(['/data-sources', '/schema', '/pipelines']);
  });

  it('opens Data Engineering on a pipeline page', () => {
    rbac = ADMIN;
    render('/pipelines/monitor');
    expect(engineering()?.getAttribute('aria-expanded')).toBe('true');
  });

  it('opens Data Engineering on a model page', () => {
    rbac = ADMIN;
    render('/schema/orders');
    expect(engineering()?.getAttribute('aria-expanded')).toBe('true');
  });

  const explorer = () => host.querySelector('[data-testid="nav-group-explorer"]') as HTMLButtonElement | null;

  it('shows the Data Explorer section, closed, to any logged-in user', () => {
    rbac = USER;
    render();

    expect(explorer()?.textContent).toBe('Data Explorer');
    expect(explorer()?.getAttribute('aria-expanded')).toBe('false');
    act(() => explorer()!.click());
    expect([...host.querySelectorAll('[role="group"] a')].map((a) => a.getAttribute('href'))).toEqual(['/explorer/dashboards', '/explorer/forms', '/explorer/playground', '/explorer/playground/sql']);
  });

  const storage = () => host.querySelector('[data-testid="nav-group-storage"]') as HTMLButtonElement | null;
  const storageLinks = () => [...host.querySelectorAll('#nav-group-storage a')].map((a) => a.getAttribute('href'));

  it('takes a platform admin from the Storage divider to the monitor, opening the group', () => {
    rbac = ADMIN;
    render();

    act(() => storage()!.click());

    expect(at).toBe('/storage');
    expect(storage()?.getAttribute('aria-expanded')).toBe('true');
    expect(storageLinks()).toEqual(['/storage', '/storage/files']);
  });

  it('only opens and closes the Storage group for other users, without the monitor', () => {
    rbac = USER;
    render();

    act(() => storage()!.click());

    expect(at).toBe('/api');
    expect(storage()?.getAttribute('aria-expanded')).toBe('true');
    expect(storageLinks()).toEqual(['/storage/files']);
    act(() => storage()!.click());
    expect(storage()?.getAttribute('aria-expanded')).toBe('false');
  });

  it('marks Monitor on /storage and Files under /storage/files', () => {
    rbac = ADMIN;
    render('/storage');
    expect(host.querySelector('[aria-current="page"]')?.getAttribute('title')).toBe('Monitor');

    act(() => root.unmount());
    root = createRoot(host);
    render('/storage/files/abc');
    expect(host.querySelector('[aria-current="page"]')?.getAttribute('title')).toBe('Files');
  });

  it('has no Data Explorer without RBAC', () => {
    rbac = NO_RBAC;
    render();
    expect(explorer()).toBeNull();
  });

  it('opens Data Explorer on a dashboard', () => {
    rbac = USER;
    render('/explorer/dashboards/abc');
    expect(explorer()?.getAttribute('aria-expanded')).toBe('true');
    expect(host.querySelector('[aria-current="page"]')?.getAttribute('title')).toBe('Dashboards');
  });

  it('marks no sidebar page on the Settings pages', () => {
    rbac = ADMIN;
    render('/settings/users');

    expect(host.querySelector('[aria-current="page"]')).toBeNull();
  });

  it('hides the admin pages from other users', () => {
    rbac = USER;
    render();

    expect(labels()).toEqual([]);
    expect(host.textContent).not.toContain('Administration');
    expect(group()).toBeNull();
    // the pipelines of the workspace only: no connection, no model
    act(() => engineering()!.click());
    expect(engineeringLinks()).toEqual(['Data Pipelines']);
  });

  it('has no Admin page without RBAC', () => {
    rbac = NO_RBAC;
    render();

    expect(labels()).toEqual(['Server Monitor']);
    act(() => engineering()!.click());
    expect(engineeringLinks()).toEqual(['Data Source', 'Data Model', 'Data Pipelines']);
    expect(group()).toBeNull();
  });

  it('marks the page of the current path', () => {
    rbac = ADMIN;
    render('/schema/orders');

    expect(host.querySelector('[aria-current="page"]')?.getAttribute('title')).toBe('Data Model');
  });

  it('collapses to icons and remembers it', () => {
    rbac = ADMIN;
    render();
    expect(host.querySelector('nav a .nav-label')?.textContent).toBe('Server Monitor');

    act(() => toggle().click());

    expect(host.querySelector('nav a .nav-label')).toBeNull();
    expect(toggle().getAttribute('aria-expanded')).toBe('false');
    expect(window.localStorage.getItem('playground:sidebar-collapsed')).toBe('true');

    act(() => root.unmount());
    root = createRoot(host);
    render();
    expect(host.querySelector('nav a .nav-label')).toBeNull();
  });
});

describe('pageFor', () => {
  it('matches a page and its subpaths, nothing else', () => {
    expect(pageFor('/explorer/playground')?.label).toBe('Playground');
    expect(pageFor('/explorer/playground/sql/default')?.label).toBe('SQL Runner');
    expect(pageFor('/schema/x')?.label).toBe('Data Model');
    expect(pageFor('/buildings')).toBeUndefined();
    expect(pageFor('/')).toBeUndefined();
    expect(pageFor('/settings/workspaces')?.label).toBe('Workspaces');
  });

  it('gives the group and the page inside it', () => {
    expect(pageTrail('/settings/users').map((p) => p.label)).toEqual(['Settings', 'Users']);
    expect(pageTrail('/settings').map((p) => p.label)).toEqual(['Settings']);
    expect(pageTrail('/explorer/playground').map((p) => p.label)).toEqual(['Data Explorer', 'Playground']);
    expect(pageTrail('/explorer/playground/sql/sofiadb').map((p) => p.label)).toEqual(['Data Explorer', 'SQL Runner']);
    expect(pageTrail('/settings/api').map((p) => p.label)).toEqual(['Settings', 'API']);
    expect(pageTrail('/schema/orders').map((p) => p.label)).toEqual(['Data Engineering', 'Data Model']);
    expect(pageTrail('/data-sources').map((p) => p.label)).toEqual(['Data Engineering', 'Data Source']);
    expect(pageTrail('/dashboard').map((p) => p.label)).toEqual(['Server Monitor']);
    expect(pageTrail('/explorer/dashboards/abc').map((p) => p.label)).toEqual(['Data Explorer', 'Dashboards']);
    expect(pageTrail('/storage').map((p) => p.label)).toEqual(['Storage', 'Monitor']);
    expect(pageTrail('/storage/files').map((p) => p.label)).toEqual(['Storage', 'Files']);
    expect(pageTrail('/storage/files/f1').map((p) => p.label)).toEqual(['Storage', 'Files']);
  });
});
