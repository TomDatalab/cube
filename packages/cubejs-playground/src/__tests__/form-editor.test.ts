// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../components/kit', async (load) => ({ ...(await load<any>()), notify: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

// eslint-disable-next-line import/first
import { FormEditor } from '../pages/Explorer/FormEditor';
// eslint-disable-next-line import/first
import { emptyForm, newItem, serializeForm } from '../pages/Explorer/forms';

function answer(status: number, body: unknown) {
  return Promise.resolve({ status, ok: status < 300, json: () => Promise.resolve(body) });
}

describe('form editor', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    const content = emptyForm();
    content.items = [{ ...newItem('text', { x: 0, y: 0 }, []), label: 'Nome' }];
    vi.stubGlobal('fetch', vi.fn((url: string) => {
      if (url === '/cube/v1/objects/f1') {
        return answer(200, {
          id: 'f1', workspaceId: 'w1', name: 'Cadastro', type: 'form', version: 1, canWrite: true,
          encoding: 'utf8', content: serializeForm(content),
        });
      }
      return answer(200, { connections: [] });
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

  it('opens in Preview, with the brand logo, even for someone who can edit it', async () => {
    await act(async () => {
      root.render(createElement(MemoryRouter, null, createElement(FormEditor, { basePath: '/cube', id: 'f1' })));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    const q = (sel: string) => host.querySelector(sel) as HTMLElement | null;
    expect(q('[data-testid="mode-preview"]')?.getAttribute('aria-selected')).toBe('true');
    expect(q('[data-testid="form-runner"]')).not.toBeNull();
    const logos = [...host.querySelectorAll('[data-testid="form-logo"] img')].map((i) => i.getAttribute('src'));
    expect(logos).toEqual(['./form-logo-light-bg.svg', './cube-core-logo-adapted_for_dark_bg.svg']);

    await act(async () => q('[data-testid="mode-design"]')!.click());
    expect(q('[data-testid="form-logo"]')).toBeNull();
  });
});
