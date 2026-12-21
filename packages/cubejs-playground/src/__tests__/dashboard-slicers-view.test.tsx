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
import { FilterProvider, useDashboardFilters } from '../pages/Explorer/filterContext';
// eslint-disable-next-line import/first
import type { CubeMeta } from '../pages/Explorer/meta';
// eslint-disable-next-line import/first
import { SlicerView } from '../pages/Explorer/slicers';

const CUBES: CubeMeta[] = [{
  name: 'U',
  title: 'Units',
  kind: 'cube',
  measures: [{ name: 'U.count', title: 'Count', type: 'count' }],
  dimensions: [{ name: 'U.basin', title: 'Basin', type: 'string' }],
  timeDimensions: [{ name: 'U.at', title: 'At', type: 'time' }],
}];

let seen: Record<string, any> = {};
function Spy() {
  seen = useDashboardFilters().selections;
  return null;
}

describe('the new filters on the canvas', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  });

  async function show(chart: any) {
    vi.stubGlobal('fetch', vi.fn(() => Promise.resolve({
      ok: true,
      status: 200,
      json: () => Promise.resolve({ data: [{ 'U.basin': 'Santos', 'U.count': '29' }, { 'U.basin': 'Campos', 'U.count': '19' }, { 'U.basin': 'Onshore', 'U.count': '1' }] }),
    })));
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    await act(async () => {
      root.render(createElement(FilterProvider as any, {
        charts: [chart], basePath: '/cube', workspaceId: 'w1', cubes: CUBES,
      }, createElement(SlicerView, {
        chart, basePath: '/cube', workspaceId: 'w1', cubes: CUBES,
      }), createElement(Spy)));
    });
    await act(async () => { await new Promise((r) => setTimeout(r, 0)); });
  }

  it('bars: each value with its amount, a click filters by it', async () => {
    const c = newChart('slicerBars', {}, []);
    await show({ ...c, id: 'f1', wells: { field: ['U.basin'], values: ['U.count'] } });
    const bars = Array.from(host.querySelectorAll('[data-testid="slicer-bar"]'));
    expect(bars.map((b) => b.textContent)).toEqual(['Santos29', 'Campos19', 'Onshore1']);
    const widths = bars.map((b) => (b.querySelector('[data-testid="slicer-bar-fill"]') as HTMLElement).style.width);
    expect(widths[0]).toBe('100%');
    expect(parseFloat(widths[1])).toBeCloseTo((19 / 29) * 100, 3);
    await act(async () => { (bars[1] as HTMLElement).click(); });
    expect(seen.f1).toEqual({ values: ['Campos'] });
  });

  it('segmented buttons: All with the total, each value with its amount', async () => {
    const c = newChart('slicerButtons', {}, []);
    await show({ ...c, id: 'f2', wells: { field: ['U.basin'], values: ['U.count'] }, slicer: { ...c.slicer!, style: 'segmented' } });
    const segments = Array.from(host.querySelectorAll('[data-testid="slicer-segment"]'));
    expect(segments.map((s) => s.textContent)).toEqual(['All49', 'Santos29', 'Campos19', 'Onshore1']);
    expect(segments[0].getAttribute('aria-pressed')).toBe('true');
    await act(async () => { (segments[2] as HTMLElement).click(); });
    expect(seen.f2).toEqual({ values: ['Campos'] });
  });

  it('date stepper: next day from the picked date, Today', async () => {
    const c = newChart('slicerDate', {}, []);
    const chart = { ...c, id: 'f3', wells: { field: ['U.at'] }, slicer: { ...c.slicer!, stepper: true, defaults: { from: '2026-12-31' } } };
    await show(chart);
    await act(async () => { (host.querySelector('[data-testid="slicer-next"]') as HTMLElement).click(); });
    expect(seen.f3).toEqual({ from: '2027-01-01' });
    await act(async () => { (host.querySelector('[data-testid="slicer-prev"]') as HTMLElement).click(); });
    expect(seen.f3).toEqual({ from: '2026-12-31' });
    await act(async () => { (host.querySelector('[data-testid="slicer-today"]') as HTMLElement).click(); });
    expect(seen.f3.from).toMatch(/^\d{4}-\d{2}-\d{2}$/);
  });
});
