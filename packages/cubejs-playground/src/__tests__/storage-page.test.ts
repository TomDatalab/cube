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
vi.mock('../components/kit', async (load) => ({ ...(await load<any>()), notify: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

let scope: { workspace: string | null; organizationId: string | null } = { workspace: null, organizationId: null };
vi.mock('../hooks/scope', () => ({ useScope: () => scope }));

// eslint-disable-next-line import/first
import { StoragePage } from '../pages/Storage/StoragePage';

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);
const WS = [{ id: 'w1', name: 'Marketing', organizationId: 'o1', organizationName: 'Bossa' }];
const FOLDERS = [
  {
    id: 'pub', workspaceId: 'w1', parentId: null, name: 'public', restricted: false, kind: 'storage', canWrite: true, canManage: true,
  },
  {
    id: 'priv', workspaceId: 'w1', parentId: null, name: 'private', restricted: false, kind: 'storage', canWrite: true, canManage: true,
  },
  {
    id: 'sub', workspaceId: 'w1', parentId: 'pub', name: 'Reports', restricted: false, kind: 'storage', canWrite: true, canManage: false,
  },
];

describe('StoragePage', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let calls: [string, string, any][];
  let off: boolean;

  beforeEach(() => {
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: false, media: query, addListener: vi.fn(), removeListener: vi.fn(), addEventListener: vi.fn(), removeEventListener: vi.fn(),
    })) as any;
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    sessionFetchJson.mockResolvedValue({ workspaces: WS });
    calls = [];
    off = false;
    vi.stubGlobal('fetch', vi.fn((url: string, init: any = {}) => {
      calls.push([init.method ?? 'GET', url, init]);
      if (url === '/cube/v1/workspaces/w1/folders?kind=storage') return answer(200, { folders: FOLDERS });
      if (url === '/cube/v1/folders/pub/files' && (init.method ?? 'GET') === 'GET') {
        if (off) return answer(503, { error: 'Storage is not configured (CUBE_STORAGE_ENDPOINT)' });
        return answer(200, {
          files: [
            { name: 'report.pdf', size: 1536, modified: '2026-12-01T10:00:00Z' },
            { name: 'a.csv', size: 10, modified: null },
          ],
        });
      }
      if (url.startsWith('/cube/v1/folders/pub/files/') && init.method === 'PUT') return answer(201, { name: 'x', size: 3 });
      return answer(404, { error: 'no' });
    }));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    window.localStorage.clear();
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  const flush = () => act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
  const titled = (text: string) => Array.from(host.querySelectorAll('.schema-tree-title'))
    .find((t) => t.querySelector('.schema-tree-label')?.textContent === text) as HTMLElement;
  const labels = () => Array.from(host.querySelectorAll('.schema-tree-title')).map((t) => t.querySelector('.schema-tree-label')?.textContent);

  async function open(path = '/storage/files') {
    await act(async () => {
      root.render(createElement(MemoryRouter, { initialEntries: [path] },
        createElement(Route, { path: '/storage/files/:folderId?', component: StoragePage })));
    });
    await flush();
  }

  async function openWorkspace() {
    await open();
    await act(async () => titled('Marketing').click());
    await flush();
    await flush();
  }

  it('shows only the workspace chosen in the top bar', async () => {
    sessionFetchJson.mockResolvedValue({ workspaces: [...WS, { id: 'w9', name: 'Ops', organizationId: 'o2', organizationName: 'Acme' }] });
    scope = { workspace: 'w1', organizationId: null };
    try {
      await open();
      expect(titled('Marketing')).toBeTruthy();
      expect(titled('Ops')).toBeFalsy();
      expect(titled('Acme')).toBeFalsy();
      expect(host.textContent).not.toContain('Acme');
    } finally {
      scope = { workspace: null, organizationId: null };
    }
  });

  it('shows the public and private folders of a workspace, with their hints', async () => {
    await openWorkspace();
    expect(calls.some(([m, u]) => m === 'GET' && u === '/cube/v1/workspaces/w1/folders?kind=storage')).toBe(true);
    const names = labels();
    expect(names).toContain('public');
    expect(names).toContain('private');
    // Public first.
    expect(names.indexOf('public')).toBeLessThan(names.indexOf('private'));
    expect(titled('public').textContent).toContain('whole organization reads');
    expect(titled('private').textContent).toContain('workspace only');
  });

  it('lists the files of the selected folder', async () => {
    await openWorkspace();
    await act(async () => titled('public').click());
    await flush();
    await flush();
    expect(calls.some(([m, u]) => m === 'GET' && u === '/cube/v1/folders/pub/files')).toBe(true);
    const files = Array.from(host.querySelectorAll('[data-testid="file-name"]')).map((n) => n.textContent);
    expect(files).toEqual(['a.csv', 'report.pdf']);
    expect(host.textContent).toContain('1.5 KB');
    expect(host.querySelector('[data-testid="storage-breadcrumb"]')?.textContent).toContain('Bossa');
    expect(host.querySelector('[data-testid="storage-breadcrumb"]')?.textContent).toContain('public');
    // A root folder is neither renamed nor deleted.
    expect(host.querySelector('[data-testid="storage-rename-folder"]')).toBeNull();
    expect(host.querySelector('[data-testid="storage-delete-folder"]')).toBeNull();
    expect(host.querySelector('[data-testid="storage-access"]')).not.toBeNull();
  });

  it('opens a deep-linked folder and uploads a file with a PUT of its bytes', async () => {
    await open('/storage/files/pub');
    await flush();
    await flush();
    expect(host.querySelectorAll('[data-testid="file-name"]').length).toBe(2);
    const input = host.querySelector('[data-testid="storage-file-input"]') as HTMLInputElement;
    const file = new File(['abc'], 'new file.txt', { type: 'text/plain' });
    Object.defineProperty(input, 'files', { value: [file], configurable: true });
    await act(async () => {
      input.dispatchEvent(new Event('change', { bubbles: true }));
    });
    await flush();
    await flush();
    const put = calls.find(([m]) => m === 'PUT');
    expect(put?.[1]).toBe('/cube/v1/folders/pub/files/new%20file.txt');
    expect(put?.[2].body).toBe(file);
    expect(put?.[2].headers['Content-Type']).toBe('text/plain');
    expect(put?.[2].headers.Authorization).toBe('session');
    // The list is read again after the upload.
    expect(calls.filter(([m, u]) => m === 'GET' && u === '/cube/v1/folders/pub/files').length).toBeGreaterThan(1);
  });

  it('says so when storage is not configured (503)', async () => {
    off = true;
    await open('/storage/files/pub');
    await flush();
    await flush();
    const state = host.querySelector('[data-testid="storage-off"]');
    expect(state).not.toBeNull();
    expect(state?.textContent).toContain('Storage is not configured (CUBE_STORAGE_ENDPOINT)');
  });
});
