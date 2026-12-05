// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import {
  afterEach, describe, expect, it, vi,
} from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;
vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));

// eslint-disable-next-line import/first
import { newChart } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import { ElementView } from '../pages/Explorer/elements';
// eslint-disable-next-line import/first
import type { CubeMeta } from '../pages/Explorer/meta';

const CUBES: CubeMeta[] = [{
  name: 'O',
  title: 'Orders',
  kind: 'cube',
  measures: [{ name: 'O.total', title: 'Total', type: 'sum' }],
  dimensions: [{ name: 'O.city', title: 'City', type: 'string' }],
  timeDimensions: [],
}];

describe('a text box with fields', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  });

  it('shows the values of the measures and dimensions it names', async () => {
    const asked: any[] = [];
    vi.stubGlobal('fetch', vi.fn((_url: string, init: any) => {
      const { query } = JSON.parse(init.body);
      asked.push(query);
      const data = query.measures ? [{ 'O.total': '1250' }] : [{ 'O.city': 'Lima' }, { 'O.city': 'Rio' }];
      return Promise.resolve({ ok: true, status: 200, json: () => Promise.resolve({ data }) });
    }));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    const c = newChart('text', {}, []);
    const chart = { ...c, element: { ...c.element!, text: 'Revenue {O.total} in {O.city}, {O.nope}' } };
    await act(async () => {
      root.render(createElement(ElementView, {
        chart, readOnly: false, onChange: () => undefined, basePath: '/cube', workspaceId: 'w1', cubes: CUBES,
      }));
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
    expect(host.textContent).toContain('Revenue 1,250 in Lima, Rio, —');
    expect(asked).toHaveLength(2);
  });

  it('shows the text as written without a model, and asks nothing', async () => {
    const fetch = vi.fn();
    vi.stubGlobal('fetch', fetch);
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    const c = newChart('text', {}, []);
    const chart = { ...c, element: { ...c.element!, text: 'Total {O.total}' } };
    await act(async () => {
      root.render(createElement(ElementView, { chart, readOnly: true, onChange: () => undefined }));
    });
    expect(host.textContent).toContain('Total …');
    expect(fetch).not.toHaveBeenCalled();
  });
});

describe('a text box at any size', () => {
  it('spaces its lines by its own size, and keeps its top in view when centred', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    const c = newChart('text', {}, []);
    for (const effect of ['none', 'ticker'] as const) {
      const chart = { ...c, element: { ...c.element!, text: 'bossa\nsegunda linha', fontSize: 56 as const, valign: 'middle' as const, effect } };
      act(() => root.render(createElement(ElementView, { chart, readOnly: true, onChange: () => undefined })));
      const box = host.querySelector('[data-testid=element-text]') as HTMLElement;
      const text = box.firstElementChild as HTMLElement;
      // A line as tall as its letters (not the page's fixed line height).
      expect(text.style.lineHeight).toBe('1.2');
      expect(text.style.fontSize).toBe('56px');
      // Centred, but never cut at the top when it is taller than the box.
      expect(box.style.justifyContent).toBe('safe center');
    }
    act(() => root.unmount());
    host.remove();
  });
});

describe('a text box\'s look', () => {
  it('draws its font, color, decoration, spacing, case, shadow and background', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    const c = newChart('text', {}, []);
    const chart = {
      ...c,
      element: {
        ...c.element!, text: 'bossa', font: 'serif' as const, color: '#ef4444', underline: true, strike: true, case: 'upper' as const,
        spacing: 'wide' as const, lineHeight: 1.5 as const, shadow: true, background: true, backgroundColor: '#123456',
      },
    };
    act(() => root.render(createElement(ElementView, { chart, readOnly: true, onChange: () => undefined })));
    const box = host.querySelector('[data-testid=element-text]') as HTMLElement;
    const text = box.firstElementChild as HTMLElement;
    expect(text.style.fontFamily).toContain('Georgia');
    expect(text.style.color).toBe('rgb(239, 68, 68)');
    expect(text.style.textDecoration).toBe('underline line-through');
    expect(text.style.textTransform).toBe('uppercase');
    expect(text.style.letterSpacing).toBe('0.06em');
    expect(text.style.lineHeight).toBe('1.5');
    expect(text.style.textShadow).not.toBe('');
    expect(box.style.backgroundColor).toBe('rgb(18, 52, 86)');
    act(() => root.unmount());
    host.remove();
  });
});

describe('a ticker', () => {
  it('joins the lines by a bullet, with none for blank lines at the ends', () => {
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    const c = newChart('text', {}, []);
    const chart = { ...c, element: { ...c.element!, text: 'bossa\n\nnova\n', effect: 'ticker' as const } };
    act(() => root.render(createElement(ElementView, { chart, readOnly: true, onChange: () => undefined })));
    expect(host.querySelector('[data-testid=text-ticker]')!.textContent).toBe('bossa  •  nova');
    act(() => root.unmount());
    host.remove();
  });
});
