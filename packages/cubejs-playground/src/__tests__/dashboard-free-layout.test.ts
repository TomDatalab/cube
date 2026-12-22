import { describe, expect, it } from 'vitest';

import {
  bringToFront, cardLook, gridBehavior, newChart, parseContent, sendToBack,
} from '../pages/Explorer/dashboards';

const content = (extra: Record<string, unknown>, charts: unknown[] = []) => JSON.stringify({ schema: 2, charts, ...extra });

describe('a free layout, where visuals may lie over each other', () => {
  it('is a setting of the dashboard, grid unless saved as free', () => {
    expect(parseContent(content({ settings: {} })).settings.layout).toBe('grid');
    expect(parseContent(content({ settings: { layout: 'free' } })).settings.layout).toBe('free');
    expect(parseContent(content({ settings: { layout: 'nope' } })).settings.layout).toBe('grid');
  });

  it('is a setting of each panel of a stack too', () => {
    const stack = {
      id: 's', visual: 'panelStack', title: '', layout: { x: 0, y: 0, w: 12, h: 20 }, wells: {}, format: {},
      stack: { panels: [{ id: 'a', title: 'Mapa', icon: 'map', layout: 'free' }, { id: 'b', title: 'Timelines', icon: 'gantt' }], selector: 'vertical', active: 'a' },
    };
    const { charts } = parseContent(content({}, [stack]));
    expect(charts[0].stack!.panels.map((p) => p.layout)).toEqual(['free', 'grid']);
  });

  it('lets the grid overlap and stops packing the visuals up when free', () => {
    expect(gridBehavior('grid')).toEqual({ compactType: 'vertical', allowOverlap: false });
    expect(gridBehavior('free')).toEqual({ compactType: null, allowOverlap: true });
  });

  it('keeps each visual\'s place in the pile and its card (solid, translucent or none)', () => {
    const chart = (format: unknown) => ({ id: 'x', visual: 'bar', title: '', layout: { x: 0, y: 0, w: 4, h: 4 }, wells: {}, format });
    const [plain] = parseContent(content({}, [chart({})])).charts;
    expect([plain.format.z, plain.format.card]).toEqual([0, 'solid']);
    const [over] = parseContent(content({}, [chart({ z: 3, card: 'translucent' })])).charts;
    expect([over.format.z, over.format.card]).toEqual([3, 'translucent']);
    expect(parseContent(content({}, [chart({ card: 'glass' })])).charts[0].format.card).toBe('solid');
  });

  it('brings a visual to the front or sends it to the back among those on its own canvas', () => {
    const at = (id: string, z: number, parent?: { stack: string; panel: string }) => ({
      ...newChart('bar', {}, []), id, ...(parent ? { parent } : {}), format: { ...newChart('bar', {}, []).format, z },
    });
    const p = { stack: 's', panel: 'a' };
    const charts = [at('map', 0, p), at('list', 1, p), at('top', 5)] as any[];
    const front = bringToFront(charts, 'map');
    expect(front.map((c) => [c.id, c.format.z])).toEqual([['map', 2], ['list', 1], ['top', 5]]);
    const back = sendToBack(front, 'list');
    expect(back.map((c) => [c.id, c.format.z])).toEqual([['map', 3], ['list', 0], ['top', 5]]);
  });

  it('draws a card in its place in the pile only when free, with its background', () => {
    const f = { ...newChart('bar', {}, []).format, z: 4, card: 'translucent' as const };
    expect(cardLook(f, true)).toEqual({ zIndex: 4, background: 'translucent' });
    expect(cardLook(f, false)).toEqual({ zIndex: undefined, background: 'translucent' });
  });
});

describe('a free layout in the XML export', () => {
  it('goes there and back: the dashboard\'s, each panel\'s, and each visual\'s order and card', async () => {
    const { dashboardXml, parseDashboardXml } = await import('../pages/Explorer/xml');
    const stack = {
      ...newChart('panelStack', {}, []), id: 's',
      stack: { panels: [{ id: 'a', title: 'Mapa', icon: 'map' as const, layout: 'free' as const }], selector: 'vertical' as const, active: 'a' },
    };
    const over = { ...newChart('text', {}, []), id: 't', parent: { stack: 's', panel: 'a' }, format: { ...newChart('text', {}, []).format, z: 4, card: 'none' as const } };
    const xml = dashboardXml({ name: 'X', charts: [stack, over] as any, settings: { sync: true, sources: [], layout: 'free' } });
    const back = parseDashboardXml(xml);
    expect(back.settings.layout).toBe('free');
    expect(back.charts.find((c) => c.id === 's')!.stack!.panels[0].layout).toBe('free');
    const t = back.charts.find((c) => c.id === 't')!;
    expect([t.format.z, t.format.card]).toEqual([4, 'none']);
  });
});
