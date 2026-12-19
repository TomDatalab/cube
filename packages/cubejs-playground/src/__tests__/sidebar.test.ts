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

  it('shows Data Model, and nothing of the admin, to an organization owner', () => {
    rbac = { enabled: true, isAdmin: false, canModel: true, session: { token: 't', user: { id: 'u' } } } as any;
    render();
    expect(labels()).toContain('Data Model');
    expect(labels()).not.toContain('Data Source');
    expect(group()).toBeNull();
  });

  it('lists every page, the Admin group under its divider, for a platform admin', () => {
    rbac = ADMIN;
    render();

    expect(labels()).toEqual(['Server Monitor', 'Data Model', 'Data Source', 'API']);
    expect(host.textContent).toContain('Administration');
    expect(group()?.getAttribute('aria-expanded')).toBe('false');
  });

  it('opens the Admin group onto its six pages', () => {
    rbac = ADMIN;
    render();

    act(() => group()!.click());

    expect(group()?.getAttribute('aria-expanded')).toBe('true');
    expect(labels().slice(4)).toEqual(['Organizations', 'Workspaces', 'Roles', 'Rules', 'Groups', 'Users']);
    expect([...host.querySelectorAll('[role="group"] a')].map((a) => a.getAttribute('href')))
      .toEqual(['/admin/organizations', '/admin/workspaces', '/admin/roles', '/admin/rules', '/admin/groups', '/admin/users']);

    act(() => group()!.click());
    expect(labels()).toHaveLength(4);
  });

  it('puts the admin pages right under the Administration divider, closed, with no Admin row', () => {
    rbac = ADMIN;
    render();

    expect(group()?.textContent).toBe('Administration');
    expect(group()?.getAttribute('aria-expanded')).toBe('false');
    expect(host.querySelector('[title="Admin"]')).toBeNull();

    act(() => group()!.click());
    const pad = (el: Element | null) => getComputedStyle(el as Element).paddingLeft;
    expect(pad(host.querySelector('[role="group"] a'))).toBe('23px');
    expect(pad(host.querySelector('nav a[title="API"]'))).toBe('5px');
  });

  const explorer = () => host.querySelector('[data-testid="nav-group-explorer"]') as HTMLButtonElement | null;

  it('shows the Data Explorer section, closed, to any logged-in user', () => {
    rbac = USER;
    render();

    expect(explorer()?.textContent).toBe('Data Explorer');
    expect(explorer()?.getAttribute('aria-expanded')).toBe('false');
    act(() => explorer()!.click());
    expect([...host.querySelectorAll('[role="group"] a')].map((a) => a.getAttribute('href'))).toEqual(['/explorer/playground', '/explorer/playground/sql', '/explorer/dashboards', '/explorer/forms']);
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

  it('opens the group of the current page and marks the page', () => {
    rbac = ADMIN;
    render('/admin/users');

    expect(group()?.getAttribute('aria-expanded')).toBe('true');
    expect(host.querySelector('[aria-current="page"]')?.getAttribute('title')).toBe('Users');
  });

  it('hides the admin pages from other users', () => {
    rbac = USER;
    render();

    expect(labels()).toEqual(['API']);
    expect(host.textContent).not.toContain('Administration');
    expect(group()).toBeNull();
  });

  it('has no Admin page without RBAC', () => {
    rbac = NO_RBAC;
    render();

    expect(labels()).toEqual(['Server Monitor', 'Data Model', 'Data Source', 'API']);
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
    expect(pageFor('/admin/workspaces')?.label).toBe('Workspaces');
  });

  it('gives the group and the page inside it', () => {
    expect(pageTrail('/admin/users').map((p) => p.label)).toEqual(['Admin', 'Users']);
    expect(pageTrail('/admin').map((p) => p.label)).toEqual(['Admin']);
    expect(pageTrail('/explorer/playground').map((p) => p.label)).toEqual(['Data Explorer', 'Playground']);
    expect(pageTrail('/explorer/playground/sql/sofiadb').map((p) => p.label)).toEqual(['Data Explorer', 'SQL Runner']);
    expect(pageTrail('/api').map((p) => p.label)).toEqual(['API']);
    expect(pageTrail('/dashboard').map((p) => p.label)).toEqual(['Server Monitor']);
    expect(pageTrail('/explorer/dashboards/abc').map((p) => p.label)).toEqual(['Data Explorer', 'Dashboards']);
    expect(pageTrail('/storage').map((p) => p.label)).toEqual(['Storage', 'Monitor']);
    expect(pageTrail('/storage/files').map((p) => p.label)).toEqual(['Storage', 'Files']);
    expect(pageTrail('/storage/files/f1').map((p) => p.label)).toEqual(['Storage', 'Files']);
  });
});
