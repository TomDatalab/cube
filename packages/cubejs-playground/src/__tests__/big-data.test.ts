// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot, Root } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

// jsdom draws nothing on a canvas: uPlot is replaced by a stand-in that keeps what it was given.
const plots: any[] = [];
vi.mock('uplot', () => {
  class FakePlot {
    opts: any;

    data: any;

    destroyed = false;

    sizes: { width: number; height: number }[] = [];

    static paths = { bars: (o: any) => ({ bars: o }) };

    constructor(opts: any, data: any, target: HTMLElement) {
      this.opts = opts;
      this.data = data;
      const canvas = document.createElement('canvas');
      canvas.setAttribute('data-testid', 'uplot-canvas');
      target.appendChild(canvas);
      plots.push(this);
    }

    setSize(size: { width: number; height: number }) {
      this.sizes.push(size);
    }

    destroy() {
      this.destroyed = true;
    }
  }
  return { default: FakePlot };
});

import { bigColumns } from '../pages/Explorer/bigData';
import BigChart from '../pages/Explorer/BigChart';
import {
  BIG_QUERY_LIMIT, changeVisual, newChart, toCubeQuery,
} from '../pages/Explorer/dashboards';
import { BIG_VISUALS, isBig, VISUAL_BY_ID } from '../pages/Explorer/visuals';
import type { Lookup } from '../pages/Explorer/shape';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const KINDS: Record<string, 'time' | 'measure' | 'dimension'> = {
  'readings.at': 'time',
  'readings.value': 'measure',
  'readings.peak': 'measure',
  'readings.depth': 'dimension',
  'readings.pressure': 'dimension',
  'readings.well': 'dimension',
};
const look: Lookup = {
  kind: (f) => KINDS[f],
  title: (f) => f.split('.').pop()!,
  type: (f) => (f === 'readings.well' ? 'string' : f === 'readings.at' ? 'time' : 'number'),
};

const big = (visual: any, axis: string, values: string[]) => {
  const chart = changeVisual(newChart('line', { x: 0, y: 0 }, []), visual);
  return { ...chart, wells: { axis: [axis], values } };
};

describe('the big data visuals', () => {
  it('are a line, an area, a scatter and a column chart, each with one X-axis field and Y-axis fields', () => {
    expect([...BIG_VISUALS]).toEqual(['bigLine', 'bigArea', 'bigScatter', 'bigColumn']);
    BIG_VISUALS.forEach((v) => {
      expect(isBig(v)).toBe(true);
      expect(VISUAL_BY_ID[v].label).toMatch(/^Big data · /);
      expect(VISUAL_BY_ID[v].wells.map((w) => [w.id, w.accepts, w.max, w.required])).toEqual([
        ['axis', 'any', 1, true],
        ['values', 'any', undefined, true],
      ]);
    });
    expect(isBig('line')).toBe(false);
  });

  it('ask for up to 200,000 rows, in X-axis order', () => {
    expect(BIG_QUERY_LIMIT).toBe(200000);
    const byTime = toCubeQuery(big('bigLine', 'readings.at', ['readings.value']), look.kind)!;
    expect(byTime.limit).toBe(200000);
    expect(byTime.order).toEqual({ 'readings.at': 'asc' });
    // Two plain fields: the rows as they are, no grouping, ordered by X.
    const raw = toCubeQuery(big('bigScatter', 'readings.depth', ['readings.pressure']), look.kind)!;
    expect(raw).toMatchObject({ limit: 200000, dimensions: ['readings.depth', 'readings.pressure'], order: { 'readings.depth': 'asc' } });
    expect(raw.measures).toBeUndefined();
  });

  it('keep the X-axis and Y-axis fields when switching from a line chart', () => {
    const line = { ...newChart('line', { x: 0, y: 0 }, []), wells: { axis: ['readings.at'], values: ['readings.value', 'readings.peak'] } };
    expect(changeVisual(line, 'bigLine').wells).toEqual(line.wells);
  });
});

describe('the columns uPlot draws', () => {
  const chart = (axis: string, values: string[]) => ({ ...big('bigLine', axis, values), time: { ...big('bigLine', axis, values).time, granularity: 'hour' } });

  it('reads times as seconds and values as numbers, with a gap where a value is missing', () => {
    const c = chart('readings.at', ['readings.value', 'readings.peak']);
    const cols = bigColumns([
      { 'readings.at.hour': '2026-01-01T00:00:00.000', 'readings.value': '1.5', 'readings.peak': '3' },
      { 'readings.at.hour': '2026-01-01T01:00:00.000', 'readings.value': null, 'readings.peak': 4 },
    ], c as any, look);
    expect(cols.x).toBe('time');
    expect(cols.data[0]).toEqual([Date.UTC(2026, 0, 1) / 1000, Date.UTC(2026, 0, 1, 1) / 1000]);
    expect(cols.data[1]).toEqual([1.5, null]);
    expect(cols.data[2]).toEqual([3, 4]);
    expect(cols.series.map((s) => s.label)).toEqual(['value', 'peak']);
    expect(cols.rows).toBe(2);
    expect(cols.skipped).toBe(0);
  });

  it('orders numeric X values and leaves out rows with no X', () => {
    const cols = bigColumns([
      { 'readings.depth': '30', 'readings.pressure': '3' },
      { 'readings.depth': '10', 'readings.pressure': '1' },
      { 'readings.depth': null, 'readings.pressure': '9' },
      { 'readings.depth': '20', 'readings.pressure': '2' },
    ], chart('readings.depth', ['readings.pressure']) as any, look);
    expect(cols.x).toBe('number');
    expect(cols.data).toEqual([[10, 20, 30], [1, 2, 3]]);
    expect(cols.skipped).toBe(1);
  });

  it('places text X values one after another, keeping their names for the axis', () => {
    const cols = bigColumns([
      { 'readings.well': 'B-2', 'readings.value': '5' },
      { 'readings.well': 'A-1', 'readings.value': '7' },
    ], chart('readings.well', ['readings.value']) as any, look);
    expect(cols.x).toBe('category');
    expect(cols.data[0]).toEqual([0, 1]);
    expect(cols.categories).toEqual(['B-2', 'A-1']);
  });

  it('turns 200,000 rows into columns quickly', () => {
    const rows = Array.from({ length: 200000 }, (_, i) => ({ 'readings.depth': String(i), 'readings.pressure': String(i * 2) }));
    const started = performance.now();
    const cols = bigColumns(rows, chart('readings.depth', ['readings.pressure']) as any, look);
    expect(cols.data[0]).toHaveLength(200000);
    expect(performance.now() - started).toBeLessThan(1500);
  });
});

describe('the big data chart', () => {
  let host: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    plots.length = 0;
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  const rows = [
    { 'readings.depth': '1', 'readings.pressure': '10' },
    { 'readings.depth': '2', 'readings.pressure': '20' },
  ];
  const draw = async (visual: any, data = rows) => {
    await act(async () => root.render(createElement(BigChart, { chart: big(visual, 'readings.depth', ['readings.pressure']) as any, rows: data, look })));
  };

  it('draws the rows on a uPlot canvas, one series per Y-axis field', async () => {
    await draw('bigLine');
    expect(plots).toHaveLength(1);
    expect(host.querySelector('[data-testid="uplot-canvas"]')).not.toBeNull();
    expect(plots[0].data).toEqual([[1, 2], [10, 20]]);
    expect(plots[0].opts.series).toHaveLength(2);
    expect(plots[0].opts.series[1].label).toBe('pressure');
    // The legend names the X-axis field, as the cursor moves along it.
    expect(plots[0].opts.series[0].label).toBe('depth');
    expect(plots[0].opts.series[1].stroke).toMatch(/^#|^rgb/);
    // Drag on the chart to zoom in on X; a double click zooms back out.
    expect(plots[0].opts.cursor.drag.x).toBe(true);
    expect(host.querySelector('[data-testid="big-chart"]')?.getAttribute('data-points')).toBe('2');
  });

  it('fills the area, draws only points for a scatter, and bars for a column chart', async () => {
    await draw('bigArea');
    expect(plots[0].opts.series[1].fill).toBeTruthy();
    await draw('bigScatter');
    expect(plots[1].opts.series[1].paths()).toBeNull();
    expect(plots[1].opts.series[1].points.show).toBe(true);
    await draw('bigColumn');
    expect(plots[2].opts.series[1].paths).toEqual({ bars: expect.any(Object) });
    // Each new chart replaces the one before it.
    expect(plots[0].destroyed && plots[1].destroyed).toBe(true);
  });

  it("draws with the chart's palette", async () => {
    const chart = (palette: string) => {
      const c = big('bigLine', 'readings.depth', ['readings.pressure', 'readings.depth']) as any;
      return { ...c, format: { ...c.format, palette } };
    };
    await act(async () => root.render(createElement(BigChart, { chart: chart('bossa'), rows, look })));
    await act(async () => root.render(createElement(BigChart, { chart: chart('sunset'), rows, look })));
    expect(plots).toHaveLength(2);
    expect(plots[1].opts.series[1].stroke).not.toBe(plots[0].opts.series[1].stroke);
    expect(plots[1].opts.series[2].stroke).not.toBe(plots[1].opts.series[1].stroke);
  });

  it('says when the rows stopped at the limit', async () => {
    const many = Array.from({ length: 200000 }, (_, i) => ({ 'readings.depth': String(i), 'readings.pressure': '1' }));
    await draw('bigLine', many);
    expect(host.textContent).toContain('First 200,000 rows');
  });

  it('lets go of the chart when it is removed', async () => {
    await draw('bigLine');
    act(() => root.render(createElement('div')));
    expect(plots[0].destroyed).toBe(true);
  });

  it('says so when no row has an X value', async () => {
    await draw('bigLine', [{ 'readings.depth': null, 'readings.pressure': '1' }] as any);
    expect(plots).toHaveLength(0);
    expect(host.textContent).toContain('No data');
  });
});
