// @vitest-environment jsdom
// Every visual, drawn for real (recharts at a fixed size): with data it draws marks in its
// palette's colors; changing the palette or the data redraws the same mounted chart.
import { cloneElement, createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import {
  afterAll, beforeAll, describe, expect, it, vi,
} from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

// The card surface the palettes are made readable on: light, then dark.
let surface = '#ffffff';
vi.mock('../shared/useThemeColor', () => ({ useThemeColor: () => surface }));

vi.mock('recharts', async (importOriginal) => {
  const actual: any = await importOriginal();
  return {
    ...actual,
    ResponsiveContainer: ({ children }: any) => cloneElement(children, { width: 600, height: 400 }),
  };
});

// eslint-disable-next-line import/first
import { ChartBody, lookup } from '../pages/Explorer/ChartView';
// eslint-disable-next-line import/first
import { addField } from '../pages/Explorer/Panes';
// eslint-disable-next-line import/first
import { ChartSpec, newChart, toCubeQuery } from '../pages/Explorer/dashboards';
// eslint-disable-next-line import/first
import type { CubeMeta } from '../pages/Explorer/meta';
// eslint-disable-next-line import/first
import { isBig, isFilter, VISUALS, VisualId, WellId } from '../pages/Explorer/visuals';
// eslint-disable-next-line import/first
import { DASHBOARD_PALETTES, readablePalette } from '../QueryBuilderV2/utils/chart-colors';
// eslint-disable-next-line import/first
import { PALETTE_IDS } from '../pages/Explorer/visuals';

const MEASURES = ['O.m1', 'O.m2', 'O.m3', 'O.m4', 'O.m5'];
const CUBES: CubeMeta[] = [{
  name: 'O',
  title: 'O',
  kind: 'cube',
  measures: MEASURES.map((name) => ({ name, title: name, type: 'number' })),
  dimensions: [{ name: 'O.city', title: 'City', type: 'string' }, { name: 'O.status', title: 'Status', type: 'string' }],
  timeDimensions: [{ name: 'O.created', title: 'Created', type: 'time' }],
}];
const look = lookup(CUBES);

/** The chart with every well filled: dimensions from city/status, measures in order. */
function filled(visual: VisualId): ChartSpec {
  const chart = newChart(visual, {}, []);
  const wells: Partial<Record<WellId, string[]>> = {};
  let m = 0;
  const spec = VISUALS.find((v) => v.id === visual)!;
  spec.wells.forEach((w) => {
    if (w.accepts === 'measure') {
      wells[w.id] = [MEASURES[m++ % MEASURES.length]];
    } else if (w.accepts === 'any') {
      wells[w.id] = ['O.city', 'O.m1'];
    } else {
      wells[w.id] = [w.id === 'legend' || w.id === 'details' ? 'O.status' : 'O.city'];
    }
  });
  // A legend splits a series in two; keep the plain chart (and every visual comparable).
  delete wells.legend;
  return { ...chart, cube: 'O', wells: wells as any, format: { ...chart.format, animate: false } };
}

function rows(cities: string[], seed: number) {
  const out: Record<string, string>[] = [];
  cities.forEach((city, i) => ['open', 'paid'].forEach((status, j) => {
    const r: Record<string, string> = { 'O.city': city, 'O.status': status };
    MEASURES.forEach((name, k) => { r[name] = String(10 + ((i * 7 + j * 3 + k * 5 + seed) % 40)); });
    // Low < high, open/close inside, quartiles in order.
    r['O.m2'] = String(Number(r['O.m1']) + 20);
    out.push(r);
  }));
  return out;
}

const FIRST = rows(['Rio', 'Lima', 'Oslo', 'Kyiv'], 0);
const SECOND = rows(['Quito', 'Porto', 'Dakar'], 11);

let host: HTMLElement;
let root: ReturnType<typeof createRoot>;

beforeAll(() => {
  (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
  // The drawings recharts has no chart for measure their element.
  Object.defineProperty(HTMLElement.prototype, 'clientWidth', { configurable: true, get: () => 600 });
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', { configurable: true, get: () => 400 });
});
afterAll(() => {
  delete (HTMLElement.prototype as any).clientWidth;
  delete (HTMLElement.prototype as any).clientHeight;
});

async function draw(chart: ChartSpec, data: Record<string, string>[]) {
  await act(async () => {
    root.render(createElement(ChartBody, { chart, rows: data as any, look }));
  });
}

const norm = (c: string) => c.trim().toLowerCase();
/** The colors the chart paints with (fills and strokes, inline styles included). */
function colors(): Set<string> {
  const out = new Set<string>();
  host.querySelectorAll('*').forEach((el) => {
    ['fill', 'stroke', 'stop-color'].forEach((a) => {
      const v = el.getAttribute(a);
      if (v && /^(#|rgb)/i.test(v)) out.add(norm(v));
    });
    const style = (el as HTMLElement).style;
    [style?.fill, style?.stroke, style?.backgroundColor, style?.color].forEach((v) => {
      if (v && /^(#|rgb)/i.test(v)) out.add(norm(v));
    });
  });
  return out;
}

const hex = (rgb: string) => {
  const m = rgb.match(/rgba?\((\d+),\s*(\d+),\s*(\d+)/);
  return m ? `#${[m[1], m[2], m[3]].map((n) => Number(n).toString(16).padStart(2, '0')).join('')}` : rgb;
};

// Marks that show data: colored, and not part of a legend, an axis or the grid.
const CHROME = '.recharts-legend-wrapper, .recharts-cartesian-axis, .recharts-polar-angle-axis, .recharts-polar-radius-axis, .recharts-cartesian-grid, .recharts-polar-grid, .recharts-reference-line';
function dataMarks(): number {
  return [...host.querySelectorAll('path, rect, circle, polygon, line, td, [data-testid="card-value"]')]
    .filter((el) => !el.closest(CHROME))
    .filter((el) => el.tagName === 'TD' || /^(#|rgb|url)/i.test(el.getAttribute('fill') || '') || /^(#|rgb|url)/i.test(el.getAttribute('stroke') || ''))
    .length;
}

// Filters draw no data of their own.
// The big data visuals draw on a canvas (uPlot): big-data.test.ts covers them.
// The lane timeline needs its start and end: lane-timeline*.test.ts cover it.
const CHARTS = VISUALS.map((v) => v.id).filter((v) => v !== 'text' && v !== 'image' && v !== 'panelStack' && v !== 'laneTimeline' && !isFilter(v) && !isBig(v));
// Every visual paints with its palette (the table its header and rows).
const NO_PALETTE = new Set<VisualId>([]);

const SURFACES = [['light', '#ffffff'], ['dark', '#262626']] as const;
// The maps draw with WebGL (MapLibre), which jsdom has not: explorer-maps.test.ts checks their
// shapes and a browser check their drawing; here they keep only the query checks.
const MAPS = new Set<VisualId>(['filledMap', 'pointMap']);
const DRAWN = CHARTS.filter((v) => !MAPS.has(v));
const CASES = DRAWN.flatMap((v) => SURFACES.map(([name, color]) => [v, name, color] as const));

describe.each(CASES)('%s (%s theme)', (visual, _theme, card) => {
  it('draws its data, follows the palette, and redraws new data', async () => {
    surface = card;
    const shown = (id: keyof typeof DASHBOARD_PALETTES) => readablePalette(DASHBOARD_PALETTES[id], card).map(norm);
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    try {
      const chart = filled(visual);
      await draw(chart, FIRST);
      const text1 = host.textContent ?? '';
      // A card draws a number, not marks.
      if (visual !== 'card') expect(dataMarks(), 'draws colored marks for its data').toBeGreaterThan(0);
      const broken = [...host.querySelectorAll('*')].flatMap((el) => [...el.attributes]
        .filter((a) => /NaN|Infinity/.test(a.value))
        .map((a) => `<${el.tagName.toLowerCase()} ${a.name}="${a.value.slice(0, 40)}">`));
      expect(broken, 'draws no NaN geometry').toEqual([]);

      if (!NO_PALETTE.has(visual)) {
        const bossa = [...colors()].map(hex);
        const fromBossa = bossa.filter((c) => shown('bossa').includes(c));
        expect(fromBossa.length, `paints with the palette (saw ${bossa.join(' ')})`).toBeGreaterThan(0);

        for (const next of PALETTE_IDS.filter((id) => id !== 'bossa')) {
          await draw({ ...chart, format: { ...chart.format, palette: next } }, FIRST);
          const now = [...colors()].map(hex);
          const fromNext = now.filter((c) => shown(next).includes(c));
          expect(fromNext.length, `changes to ${next} (saw ${now.join(' ')})`).toBeGreaterThan(0);
          const stale = now.filter((c) => fromBossa.includes(c) && !shown(next).includes(c));
          expect(stale, `keeps no bossa color in ${next}`).toEqual([]);
        }
      }

      await draw(chart, SECOND);
      const text2 = host.textContent ?? '';
      const html2 = host.innerHTML;
      if (['card', 'gauge'].includes(visual)) {
        expect(text2, 'shows the new value').not.toEqual(text1);
      } else {
        expect(/Quito|Porto|Dakar/.test(html2) || text2 !== text1, 'shows the new categories').toBe(true);
        expect(/Kyiv/.test(text2), 'drops the old categories').toBe(false);
      }
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
});

describe('palettes', () => {
  it.each(SURFACES)('stay distinct from each other once readable on the %s theme', (_name, card) => {
    const firsts = PALETTE_IDS.map((id) => readablePalette(DASHBOARD_PALETTES[id], card).slice(0, 3).join());
    expect(new Set(firsts).size).toBe(PALETTE_IDS.length);
  });
});

describe('queries', () => {
  it.each(CHARTS)('%s asks for every field in its wells', (visual) => {
    const chart = filled(visual);
    const q = toCubeQuery(chart, look.kind);
    expect(q, 'builds a query').not.toBeNull();
    const asked = new Set<string>([...(q!.measures ?? []), ...(q!.dimensions ?? []), ...((q!.timeDimensions ?? []).map((t: any) => t.dimension))]);
    const fields = Object.values(chart.wells).flat() as string[];
    fields.forEach((f) => expect(asked.has(f), `${f} is in the query`).toBe(true));
  });
});

// Real data: a time field on the axis (its rows keyed with the granularity), and a legend field
// splitting the series.
const MONTHS = ['2026-01-01T00:00:00.000', '2026-02-01T00:00:00.000', '2026-03-01T00:00:00.000', '2026-04-01T00:00:00.000'];
function timeRows(seed: number) {
  return rows(['Rio', 'Lima', 'Oslo', 'Kyiv'], seed).map((r, i) => ({ ...r, 'O.created.month': MONTHS[Math.floor(i / 2)] }));
}

const WITH_VARIANTS = DRAWN.filter((v) => VISUALS.find((x) => x.id === v)!.wells.some((w) => (w.id === 'axis' && w.accepts !== 'measure') || w.id === 'legend'));

describe.each(WITH_VARIANTS)('%s with real-data wells', (visual) => {
  const spec = VISUALS.find((v) => v.id === visual)!;
  const variants: [string, (c: ChartSpec) => ChartSpec, Record<string, string>[]][] = [];
  if (spec.wells.some((w) => w.id === 'axis' && w.accepts !== 'measure')) {
    variants.push(['a time axis', (c) => ({ ...c, wells: { ...c.wells, axis: ['O.created'] } }), timeRows(0)]);
  }
  if (spec.wells.some((w) => w.id === 'legend')) {
    variants.push(['a legend field', (c) => ({ ...c, wells: { ...c.wells, legend: ['O.status'] } }), FIRST]);
  }
  it.each(variants)('draws with %s', async (_name, change, data) => {
    surface = '#ffffff';
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    try {
      const chart = change(filled(visual));
      const q = toCubeQuery(chart, look.kind)!;
      expect(q, 'builds a query').not.toBeNull();
      await draw(chart, data);
      if (visual !== 'card') expect(dataMarks(), 'draws colored marks for its data').toBeGreaterThan(0);
      const broken = [...host.querySelectorAll('*')].flatMap((el) => [...el.attributes]
        .filter((a) => /NaN|Infinity/.test(a.value)).map((a) => `<${el.tagName.toLowerCase()} ${a.name}>`));
      expect(broken, 'draws no NaN geometry').toEqual([]);
      if (_name === 'a time axis' && !['card'].includes(visual)) {
        expect(/2026|Jan|Feb|Mar/.test(host.textContent ?? '') || ['pie', 'donut', 'treemap', 'sunburst', 'funnel', 'radialBar', 'nightingale', 'twoLevelPie', 'gauge', 'timeline', 'scatter', 'bubble'].includes(visual), 'labels the months').toBe(true);
      }
    } finally {
      act(() => root.unmount());
      host.remove();
    }
  });
});

describe('adding fields from the Data pane', () => {
  it.each(CHARTS)('%s gets a query once a dimension and enough measures are added', (visual) => {
    let chart: ChartSpec = { ...newChart(visual, {}, []), cube: 'O' };
    const steps = ['O.city', ...MEASURES, 'O.status'];
    let n = 0;
    while (!toCubeQuery(chart, look.kind) && n < steps.length) {
      chart = addField(chart, steps[n], look.kind(steps[n]));
      n += 1;
    }
    expect(toCubeQuery(chart, look.kind), `wells: ${JSON.stringify(chart.wells)}`).not.toBeNull();
  });
});
