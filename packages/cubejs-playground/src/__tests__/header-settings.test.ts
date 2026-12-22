// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

let rbac: any;
vi.mock('../hooks', () => ({ useRbac: () => rbac, usePlaygroundContext: () => ({ basePath: '/cube' }) }));
vi.mock('../components/Header/WorkspaceSelector', () => ({ WorkspaceSelector: () => null }));
vi.mock('../components/ThemeSwitcher', () => ({ ThemeSwitcher: () => null }));

// eslint-disable-next-line import/first
import Header from '../components/Header/Header';

describe('the gear of the top bar', () => {
  let root: ReturnType<typeof createRoot>;
  let host: HTMLElement;

  function render(pathname: string) {
    act(() => root.render(createElement(MemoryRouter, { initialEntries: [pathname] }, createElement(Header, { pathname }))));
  }
  const gear = () => host.querySelector('[data-testid="settings-gear"]');

  beforeEach(() => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  it('opens Settings for a platform admin', () => {
    rbac = { isAdmin: true, session: { user: { id: 'a', username: 'admin' } } };
    render('/api');
    expect(gear()?.getAttribute('href')).toBe('/settings');
    expect(gear()?.getAttribute('aria-label')).toBe('Settings');
  });

  it('names the sign-out button in English', () => {
    rbac = { isAdmin: true, session: { user: { id: 'a', username: 'admin' } } };
    render('/api');
    const out = host.querySelector('button[aria-label="Sign out"]');
    expect(out?.getAttribute('title')).toBe('Sign out');
    expect(host.querySelector('[aria-label="Sair"]')).toBeNull();
  });

  it('opens Settings (the API) for other users too, and is not there before a login', () => {
    rbac = { enabled: true, isAdmin: false, session: { user: { id: 'u', username: 'ann' } } };
    render('/api');
    expect(gear()?.getAttribute('href')).toBe('/settings');
    rbac = { enabled: true, isAdmin: true, session: null };
    render('/api');
    expect(gear()).toBeNull();
  });

  it('is there without RBAC, where the API is open', () => {
    rbac = { enabled: false, isAdmin: true, session: null };
    render('/dashboard');
    expect(gear()).not.toBeNull();
  });

  it('names the Settings page and its section in the title', () => {
    rbac = { isAdmin: true, session: { user: { id: 'a', username: 'admin' } } };
    render('/settings/users');
    expect(host.querySelector('[data-testid="page-title"]')?.textContent).toBe('SettingsUsers');
  });
});
