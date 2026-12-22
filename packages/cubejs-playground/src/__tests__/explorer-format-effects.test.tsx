// @vitest-environment jsdom
// Every Format option the pane shows for a visual changes what the visual draws: the real pane
// drives the real chart (recharts at a fixed size), one option at a time from the defaults.
import {
  cloneElement, createElement, act, useState,
} from 'react';
import { createRoot } from 'react-dom/client';
import {
  afterAll, beforeAll, describe, expect, it, vi,
} from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../shared/useThemeColor', () => ({ useThemeColor: () => '#ffffff' }));
vi.mock('recharts', async (importOriginal) => {
  const actual: any = await importOriginal();
  return {
    ...actual,
    ResponsiveContainer: ({ children }: any) => cloneElement(children, { width: 600, height: 400 }),
  };
});
// The kit's select as a native one, so the test can pick every option.
vi.mock('@/components/kit', async (importOriginal) => {
  const actual: any = await importOriginal();
  return {
    ...actual,
    SimpleSelect: ({
      value, options, onChange, disabled,
    }: any) => createElement(
      'select',
      {
        value, disabled, 'data-simple-select': '', onChange: (e: any) => onChange(e.target.value),
      },
      options.map((o: any) => createElement('option', { key: o.value, value: o.value }, o.label)),
    ),
  };
});

// eslint-disable-next-line import/first
import { ChartBody, lookup } from '../pages/Explorer/ChartView';
// eslint-disable-next-line import/first
import { ChartSpec, newChart } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import type { CubeMeta } from '../pages/Explorer/meta';
// eslint-disable-next-line import/first
import { VisualizationsPane } from '../pages/Explorer/Panes';
// eslint-disable-next-line import/first
import { isBig, isFilter, VISUALS, VisualId, WellId } from '../pages/Explorer/visuals';

const MEASURES = ['O.m1', 'O.m2', 'O.m3', 'O.m4', 'O.m5'];
const CUBES: CubeMeta[] = [{
  name: 'O',
  title: 'O',
  kind: 'cube',
  measures: MEASURES.map((name) => ({ name, title: name, type: 'number' })),
  dimensions: [{ name: 'O.city', title: 'City', type: 'string' }, { name: 'O.status', title: 'Status', type: 'string' }],
  timeDimensions: [],
}];
const look = lookup(CUBES);

function filled(visual: VisualId): ChartSpec {
  const chart = newChart(visual, {}, []);
  const wells: Partial<Record<WellId, string[]>> = {};
  let m = 0;
  VISUALS.find((v) => v.id === visual)!.wells.forEach((w) => {
    if (w.accepts === 'measure') wells[w.id] = w.max === 1 ? [MEASURES[m++ % 5]] : [MEASURES[m++ % 5], MEASURES[m++ % 5]];
    else if (w.accepts === 'any') wells[w.id] = ['O.city', 'O.m1'];
    else if (w.id !== 'legend') wells[w.id] = [w.id === 'details' ? 'O.status' : 'O.city'];
  });
  return { ...chart, cube: 'O', wells: wells as any, format: { ...chart.format, animate: false } };
}

const CITIES = Array.from({ length: 30 }, (_, i) => `City ${String(i + 1).padStart(2, '0')}`);
const ROWS = CITIES.flatMap((city, i) => ['open', 'paid'].map((status, j) => {
  const r: Record<string, string> = { 'O.city': city, 'O.status': status };
  // Positive and negative values, so the options about signs have something to act on.
  MEASURES.forEach((name, k) => { r[name] = String(((i * 7 + j * 5 + k * 3) % 23) - 6); });
  r['O.m2'] = String(Number(r['O.m1']) + 15);
  return r;
}));

let host: HTMLElement;
let root: ReturnType<typeof createRoot>;
let setChart: (c: ChartSpec) => void = () => undefined;

function Harness({ initial }: { initial: ChartSpec }) {
  const [chart, set] = useState(initial);
  setChart = set;
  return createElement('div', null,
    createElement('div', { 'data-testid': 'pane' }, createElement(VisualizationsPane as any, {
      chart, readOnly: false, tab: 'format', onTab: () => undefined, onAdd: () => undefined, onExample: () => undefined,
      onChange: set, kindOf: look.kind, titleOf: look.title, cubes: CUBES,
    })),
    createElement('div', { 'data-testid': 'out' }, createElement(ChartBody, { chart, rows: ROWS as any, look })));
}

beforeAll(() => {
  (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => 400 });
});
afterAll(() => {
  delete (HTMLElement.prototype as any).clientWidth;
  delete (HTMLElement.prototype as any).clientHeight;
});

// jsdom's selector engine (nwsapi) caches the siblings of the elements it matched against
// `:nth-*` and `:first-child`, and empties that cache only after some queries: the hundreds of charts
// this file draws and removes stay in memory through it (over 3 GB, past the CI runner's heap).
// Emptied after each chart. Only jsdom has it; browsers match selectors natively.
function releaseSelectorCache() {
  const impl = Object.getOwnPropertySymbols(document).find((s) => String(s) === 'Symbol(impl)');
  const doc: any = impl && (document as any)[impl];
  [doc?._nwsapi, doc?._nwsapiDontThrow].forEach((nw: any) => {
    nw?.Snapshot?.nthElement?.(null, 2);
    nw?.Snapshot?.nthOfType?.(null, 2);
  });
}

const out = () => host.querySelector('[data-testid="out"]')!.innerHTML;
const pane = () => host.querySelector('[data-testid="pane"]')!;
const labelOf = (el: Element) => (el.closest('div')?.querySelector('span')?.textContent
  ?? el.closest('label')?.textContent ?? el.getAttribute('aria-label') ?? '?').trim();

type Control = { label: string; apply: () => void };

/** Every option the pane offers now, each as a change to apply. */
function controls(): Control[] {
  const list: Control[] = [];
  pane().querySelectorAll('[role="switch"]').forEach((el, i) => {
    if ((el as HTMLButtonElement).disabled) return;
    const on = el.getAttribute('aria-checked') === 'true' ? 'off' : 'on';
    list.push({ label: `${el.closest('label')?.textContent?.trim() ?? '?'} ${on}`, apply: () => (pane().querySelectorAll('[role="switch"]')[i] as HTMLElement).click() });
  });
  pane().querySelectorAll('select[data-simple-select]').forEach((el, i) => {
    const sel = el as HTMLSelectElement;
    if (sel.disabled) return;
    Array.from(sel.options).filter((o) => o.value !== sel.value).forEach((o) => {
      list.push({
        label: `${labelOf(sel.parentElement!)} = ${o.textContent}`,
        apply: () => {
          const now = pane().querySelectorAll('select[data-simple-select]')[i] as HTMLSelectElement;
          // The native setter: React tracks the value and ignores a plain assignment.
          Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!.call(now, o.value);
          now.dispatchEvent(new Event('change', { bubbles: true }));
        },
      });
    });
  });
  pane().querySelectorAll('[role="radiogroup"][aria-label="Palette"] [role="radio"]').forEach((el, i) => {
    if (el.getAttribute('aria-checked') === 'true') return;
    list.push({ label: `palette ${el.textContent?.slice(0, 8)}`, apply: () => (pane().querySelectorAll('[role="radiogroup"][aria-label="Palette"] [role="radio"]')[i] as HTMLElement).click() });
  });
  return list;
}

// Options that change nothing here by their nature: motion, hover and pointer; the title, which
// the card's frame draws; and those that wait on the data (gaps to connect, a target to set, zero
// inside the scale, one series to color by sign, more labels than fit along X).
const AT_REST = /Animat|Duration|Easing|Speed|Tooltip|Sync|Zoom|Scroll|Grow on hover|Show title|Connect gaps|Reference line = (Zero|Target)|Color by sign|X labels = /i;

// The maps draw with WebGL (MapLibre), which jsdom has not: their options are checked in a browser.
// Filters have their own pane (Selection, Layout, Default), tested with the filters.
// The big data visuals draw on a canvas (uPlot): big-data.test.ts covers them.
// The lane timeline needs its start and end: lane-timeline*.test.ts cover it.
const CHARTS = VISUALS.map((v) => v.id).filter((v) => !['text', 'image', 'panelStack', 'laneTimeline', 'filledMap', 'pointMap'].includes(v) && !isFilter(v) && !isBig(v));
const report: string[] = [];

describe('format options', () => {

  it.each(CHARTS)('%s: every option changes the drawing', async (visual) => {
    const base = filled(visual);
    const mount = async () => {
      host = document.createElement('div');
      document.body.appendChild(host);
      root = createRoot(host);
      await act(async () => { root.render(createElement(Harness, { initial: base })); });
    };
    const unmount = () => {
      act(() => root.unmount());
      host.remove();
      releaseSelectorCache();
    };
    await mount();
    const count = controls().length;
    unmount();
    expect(count).toBeGreaterThan(0);
    // Each option on a freshly drawn chart, so one cannot leave state behind for the next.
    for (let i = 0; i < count; i += 1) {
      await mount();
      try {
        const before = out();
        const c = controls()[i];
        await act(async () => c.apply());
        if (out() === before && !AT_REST.test(c.label)) report.push(`${visual}: ${c.label}`);
      } finally {
        unmount();
      }
    }
    expect(report.filter((r) => r.startsWith(`${visual}:`)), 'options the pane shows that change nothing').toEqual([]);
    // One fresh chart per option: the busiest visuals take a while.
  }, 60_000);
});
