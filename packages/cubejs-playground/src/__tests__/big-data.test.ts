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

    static paths = { bars: (o: any) => ({ bars: o }), spline: (o: any) => ({ spline: o ?? {} }), stepped: (o: any) => ({ stepped: o }) };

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

import { bigColumns, heatCells, stack } from '../pages/Explorer/bigData';
import {
  drawBoxes, drawBubbles, drawCandles, drawHeat,
} from '../pages/Explorer/bigDraw';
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
  it('are every chart uPlot draws, each with one X-axis field', () => {
    expect([...BIG_VISUALS]).toEqual([
      'bigLine', 'bigSpline', 'bigStepped', 'bigArea', 'bigStackedArea', 'bigBand', 'bigDualAxis',
      'bigScatter', 'bigBubble', 'bigColumn', 'bigStackedColumn', 'bigBar',
      'bigCandlestick', 'bigBoxPlot', 'bigHeatmap', 'bigSparkline',
    ]);
    BIG_VISUALS.forEach((v) => {
      expect(isBig(v)).toBe(true);
      expect(VISUAL_BY_ID[v].label).toMatch(/^Big data · /);
      expect(VISUAL_BY_ID[v].wells[0]).toMatchObject({ id: 'axis', accepts: 'any', max: 1, required: true });
      expect(VISUAL_BY_ID[v].wells.every((w) => w.required || w.id === 'values')).toBe(true);
    });
    const wells = (v: any) => VISUAL_BY_ID[v as keyof typeof VISUAL_BY_ID].wells.map((w) => w.id);
    expect(wells('bigLine')).toEqual(['axis', 'values']);
    expect(wells('bigDualAxis')).toEqual(['axis', 'values', 'values2']);
    expect(wells('bigBand')).toEqual(['axis', 'low', 'high', 'values']);
    expect(wells('bigBubble')).toEqual(['axis', 'values', 'size']);
    expect(wells('bigCandlestick')).toEqual(['axis', 'open', 'high', 'low', 'close']);
    expect(wells('bigBoxPlot')).toEqual(['axis', 'qmin', 'q1', 'median', 'q3', 'qmax']);
    expect(wells('bigHeatmap')).toEqual(['axis', 'details', 'values']);
    expect(VISUAL_BY_ID.bigHeatmap.wells.map((w) => w.label)).toEqual(['X-axis', 'Y-axis', 'Color']);
    expect(VISUAL_BY_ID.bigBand.wells.find((w) => w.id === 'values')?.required).toBeFalsy();
    expect(isBig('line')).toBe(false);
  });

  it('ask for the fields of every well', () => {
    const candle = { ...big('bigCandlestick', 'readings.at', []), wells: { axis: ['readings.at'], open: ['readings.value'], high: ['readings.peak'], low: ['readings.depth'], close: ['readings.pressure'] } };
    const q = toCubeQuery(candle as any, look.kind)!;
    expect(q.measures).toEqual(['readings.value', 'readings.peak']);
    expect(q.dimensions).toEqual(['readings.depth', 'readings.pressure']);
    expect(q.limit).toBe(200000);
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
    // The same text is the same place on X.
    const again = bigColumns([
      { 'readings.well': 'A-1', 'readings.value': '5' },
      { 'readings.well': 'A-1', 'readings.value': '6' },
      { 'readings.well': 'B-2', 'readings.value': '7' },
    ], chart('readings.well', ['readings.value']) as any, look);
    expect(again.data[0]).toEqual([0, 0, 1]);
    expect(again.categories).toEqual(['A-1', 'B-2']);
  });

  it('reads the Y fields of every well in order, naming the well of each', () => {
    const c = { ...big('bigBand', 'readings.depth', []), wells: { axis: ['readings.depth'], low: ['readings.value'], high: ['readings.peak'], values: ['readings.pressure'] } };
    const cols = bigColumns([{ 'readings.depth': '1', 'readings.value': '2', 'readings.peak': '5', 'readings.pressure': '3' }], c as any, look);
    expect(cols.data).toEqual([[1], [2], [5], [3]]);
    expect(cols.series.map((x) => x.well)).toEqual(['low', 'high', 'values']);
  });

  it('stacks the series, each on the ones before it, a gap counting as nothing', () => {
    expect(stack([[1, 2, null], [10, null, 30], [100, 200, 300]])).toEqual([[1, 2, 0], [11, 2, 30], [111, 202, 330]]);
  });

  it('lays a heat map out as cells: X, the Y category, and the value', () => {
    const c = { ...big('bigHeatmap', 'readings.depth', []), wells: { axis: ['readings.depth'], details: ['readings.well'], values: ['readings.value'] } };
    const cells = heatCells([
      { 'readings.depth': '1', 'readings.well': 'B', 'readings.value': '5' },
      { 'readings.depth': '1', 'readings.well': 'A', 'readings.value': '1' },
      { 'readings.depth': '2', 'readings.well': 'B', 'readings.value': null },
      { 'readings.depth': null, 'readings.well': 'A', 'readings.value': '9' },
    ], c as any, look);
    expect(cells.yCategories).toEqual(['A', 'B']);
    expect(cells.data).toEqual([[1, 1, 2], [1, 0, 1]]);
    expect(cells.values).toEqual([5, 1, null]);
    expect(cells.range).toEqual([1, 5]);
    expect(cells.xLabel).toBe('depth');
    expect(cells.yLabel).toBe('well');
    expect(cells.skipped).toBe(1);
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

  const render = async (visual: any, wells: Record<string, string[]>, data: any[] = rows) => {
    const c = { ...big(visual, 'readings.depth', []), wells: { axis: ['readings.depth'], ...wells } };
    await act(async () => root.render(createElement(BigChart, { chart: c as any, rows: data, look })));
    return plots[plots.length - 1];
  };
  const three = [
    { 'readings.depth': '1', 'readings.pressure': '10', 'readings.value': '1', 'readings.peak': '2', 'readings.well': 'A' },
    { 'readings.depth': '2', 'readings.pressure': '20', 'readings.value': '3', 'readings.peak': '4', 'readings.well': 'B' },
  ];

  it('writes years and other small numbers in full on the axes, big ones short', async () => {
    const plot = await render('bigLine', { values: ['readings.pressure'] });
    expect(plot.opts.axes[0].values(null, [1990, 2000.5, 25000])).toEqual(['1990', '2000.5', '25K']);
    expect(plot.opts.axes[1].values(null, [0, 2500, 1200000])).toEqual(['0', '2500', '1.2M']);
  });

  it('draws a smooth line and steps', async () => {
    expect((await render('bigSpline', { values: ['readings.pressure'] })).opts.series[1].paths).toEqual({ spline: expect.any(Object) });
    expect((await render('bigStepped', { values: ['readings.pressure'] })).opts.series[1].paths).toEqual({ stepped: { align: 1 } });
  });

  it('stacks areas and columns, showing each value as it is', async () => {
    for (const visual of ['bigStackedArea', 'bigStackedColumn']) {
      const plot = await render(visual, { values: ['readings.value', 'readings.pressure'] }, three);
      expect(plot.data).toEqual([[1, 2], [1, 3], [11, 23]]);
      expect(plot.opts.bands).toEqual([{ series: [2, 1] }]);
      expect(plot.opts.series[2].value(null, 11, 2, 0)).toBe('10');
      expect(plot.opts.series[2].fill).toBeTruthy();
    }
    expect(plots[plots.length - 1].opts.series[1].paths).toEqual({ bars: expect.any(Object) });
  });

  it('fills between the low and the high of a band, with a line through it', async () => {
    const plot = await render('bigBand', { low: ['readings.value'], high: ['readings.peak'], values: ['readings.pressure'] }, three);
    expect(plot.opts.series.map((x: any) => x.label)).toEqual(['depth', 'value', 'peak', 'pressure']);
    expect(plot.opts.bands).toEqual([{ series: [2, 1], fill: expect.any(String) }]);
  });

  it('puts the second fields on a Y-axis of their own, on the right', async () => {
    const plot = await render('bigDualAxis', { values: ['readings.value'], values2: ['readings.pressure'] }, three);
    expect(plot.opts.series[1].scale).toBe('y');
    expect(plot.opts.series[2].scale).toBe('y2');
    expect(plot.opts.axes).toHaveLength(3);
    expect(plot.opts.axes[2]).toMatchObject({ scale: 'y2', side: 1 });
  });

  it('lays bars on their side, X down the left', async () => {
    const plot = await render('bigBar', { values: ['readings.pressure'] });
    expect(plot.opts.scales.x).toMatchObject({ ori: 1, dir: -1 });
    expect(plot.opts.scales.y).toMatchObject({ ori: 0, dir: 1 });
    expect(plot.opts.axes[0].side).toBe(3);
    expect(plot.opts.series[1].paths).toEqual({ bars: expect.any(Object) });
  });

  it('draws a sparkline with no axes and no legend', async () => {
    const plot = await render('bigSparkline', { values: ['readings.pressure'] });
    expect(plot.opts.axes.every((a: any) => a.show === false)).toBe(true);
    expect(plot.opts.legend.show).toBe(false);
  });

  it('draws bubbles, candles, boxes and heat cells itself, after uPlot lays out the axes', async () => {
    const custom = [
      ['bigBubble', { values: ['readings.pressure'], size: ['readings.value'] }, 2],
      ['bigCandlestick', { open: ['readings.value'], high: ['readings.peak'], low: ['readings.value'], close: ['readings.peak'] }, 4],
      ['bigBoxPlot', { qmin: ['readings.value'], q1: ['readings.value'], median: ['readings.peak'], q3: ['readings.peak'], qmax: ['readings.pressure'] }, 5],
    ] as const;
    for (const [visual, wells, series] of custom) {
      const plot = await render(visual, wells as any, three);
      expect(plot.opts.hooks.draw).toHaveLength(1);
      expect(plot.opts.series).toHaveLength(series + 1);
      plot.opts.series.slice(1).forEach((x: any) => expect(x.paths()).toBeNull());
    }
    const heat = await render('bigHeatmap', { details: ['readings.well'], values: ['readings.value'] }, three);
    expect(heat.data).toEqual([[1, 2], [0, 1]]);
    expect(heat.opts.scales.y.range()).toEqual([-0.5, 1.5]);
    expect(heat.opts.axes[1].values(null, [0, 0.5, 1])).toEqual(['A', '', 'B']);
    // Room for the longest category name, within reason.
    const wide = await render('bigHeatmap', { details: ['readings.well'], values: ['readings.value'] }, three.map((r, i) => ({ ...r, 'readings.well': i ? 'gas and condensate' : 'oil' })));
    expect(wide.opts.axes[1].size).toBeGreaterThan(heat.opts.axes[1].size);
    expect(wide.opts.axes[1].size).toBeGreaterThanOrEqual(110);
    expect(wide.opts.axes[1].size).toBeLessThanOrEqual(180);
    expect(heat.opts.hooks.draw).toHaveLength(1);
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

describe('what the big data charts draw themselves', () => {
  // A canvas that keeps what was drawn on it.
  const canvas = () => {
    const calls: [string, ...any[]][] = [];
    const styles: string[] = [];
    const ctx: any = new Proxy({}, {
      get: (_, name: string) => (name === 'calls' ? calls : name === 'styles' ? styles : (...args: any[]) => { calls.push([name, ...args]); }),
      set: (_, name: string, value) => {
        if (name === 'fillStyle' || name === 'strokeStyle') styles.push(String(value));
        return true;
      },
    });
    return ctx;
  };
  const plot = (data: any[]) => ({
    ctx: canvas(), data, bbox: { left: 0, top: 0, width: 1000, height: 500 },
    valToPos: (v: number) => v * 10,
  });
  const count = (u: any, name: string) => u.ctx.calls.filter((c: any[]) => c[0] === name).length;

  it('draws a bubble per point with a value, the bigger value the bigger', () => {
    const u = plot([[1, 2, 3], [5, null, 7]]);
    drawBubbles(u as any, [1, 4, 100], '#336699');
    const arcs = u.ctx.calls.filter((c: any[]) => c[0] === 'arc');
    expect(arcs).toHaveLength(2);
    expect(arcs[1][3]).toBeGreaterThan(arcs[0][3]);
  });

  it('draws a candle per point: a wick from low to high, a body from open to close, colored by its direction', () => {
    const u = plot([[1, 2, 3], [10, 10, null], [12, 11, 1], [8, 9, 1], [11, 9, 1]]);
    drawCandles(u as any, '#00aa00', '#cc0000');
    expect(count(u, 'fillRect')).toBe(2);
    expect(u.ctx.styles).toContain('#00aa00');
    expect(u.ctx.styles).toContain('#cc0000');
  });

  it('draws a box per point with its whiskers and median', () => {
    const u = plot([[1, 2], [1, 2], [2, 3], [3, 4], [4, 5], [5, 6]]);
    drawBoxes(u as any, '#336699');
    expect(count(u, 'strokeRect')).toBe(2);
    expect(count(u, 'fillRect')).toBe(2);
  });

  it('draws a cell per value, the higher the value the stronger the color', () => {
    const u = plot([[1, 1, 2], [0, 1, 0]]);
    drawHeat(u as any, [1, 5, null], [1, 5], '#336699');
    expect(count(u, 'fillRect')).toBe(2);
    // The palette's color, see-through by the value: #rrggbbaa.
    const alpha = u.ctx.styles.filter((c: string) => /^#336699[0-9a-f]{2}$/i.test(c)).map((c: string) => parseInt(c.slice(7), 16));
    expect(alpha).toHaveLength(2);
    expect(alpha[1]).toBeGreaterThan(alpha[0]);
  });
});
