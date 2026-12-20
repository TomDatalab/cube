// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter, Route } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

let rbac: any;
vi.mock('../hooks', () => ({ useRbac: () => rbac, usePlaygroundContext: () => ({ basePath: '/cube' }) }));
vi.mock('../pages/Api/ApiPage', () => ({ ApiPage: () => createElement('div', { 'data-testid': 'api-page' }) }));
vi.mock('../pages/Admin/AdminPage', () => ({ AdminPage: () => createElement('div', { 'data-testid': 'admin-page' }) }));

// eslint-disable-next-line import/first
import { SettingsPage } from '../pages/Settings/SettingsPage';

describe('the Settings page', () => {
  let root: ReturnType<typeof createRoot>;
  let host: HTMLElement;
  let at: string;

  function render(pathname: string) {
    act(() => root.render(createElement(MemoryRouter, { initialEntries: [pathname] },
      createElement(Route, { path: '/settings', component: SettingsPage }),
      createElement(Route, { path: '*', render: ({ location }: any) => { at = location.pathname; return null; } }))));
  }
  const menu = () => [...host.querySelectorAll('[data-testid="settings-menu"] a')].map((a) => a.textContent);

  beforeEach(() => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  it('shows the API, with the whole menu, to a platform admin', () => {
    rbac = { enabled: true, isAdmin: true, session: { user: { id: 'a' } } };
    render('/settings/api');
    expect(host.querySelector('[data-testid="api-page"]')).not.toBeNull();
    expect(menu()).toEqual(['Organizations', 'Workspaces', 'Roles', 'Rules', 'Groups', 'Users', 'API']);
    expect(host.querySelector('[aria-current="page"]')?.textContent).toBe('API');
  });

  it('shows the administration to a platform admin', () => {
    rbac = { enabled: true, isAdmin: true, session: { user: { id: 'a' } } };
    render('/settings/users');
    expect(host.querySelector('[data-testid="admin-page"]')).not.toBeNull();
  });

  it('sends other users, and everyone without RBAC, to the API', () => {
    rbac = { enabled: true, isAdmin: false, session: { user: { id: 'u' } } };
    render('/settings/users');
    expect(at).toBe('/settings/api');
    expect(menu()).toEqual(['API']);

    rbac = { enabled: false, isAdmin: true, session: null };
    render('/settings');
    expect(at).toBe('/settings/api');
  });
});
