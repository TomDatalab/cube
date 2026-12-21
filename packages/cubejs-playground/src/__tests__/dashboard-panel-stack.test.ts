import { describe, expect, it } from 'vitest';

import {
  addPanel, chartsIn, moveToPanel, newChart, parseContent, removePanel, removeWithChildren, serialize, topCharts,
} from '../pages/Explorer/dashboards';
import { isElement, VISUAL_BY_ID } from '../pages/Explorer/visuals';

const chart = (visual: any, id: string, parent?: { stack: string; panel: string }) => ({ ...newChart(visual, {}, []), id, ...(parent ? { parent } : {}) });

function board() {
  const stack = chart('panelStack', 's1');
  const [p1, p2] = stack.stack!.panels;
  return {
    stack,
    p1,
    p2,
    charts: [
      stack,
      chart('card', 'a', { stack: 's1', panel: p1.id }),
      chart('table', 'b', { stack: 's1', panel: p2.id }),
      chart('slicerButtons', 'f'),
    ],
  };
}

describe('a panel stack', () => {
  it('starts with two panels, a horizontal selector, the first one shown', () => {
    const s = chart('panelStack', 's1');
    expect(isElement('panelStack')).toBe(true);
    expect(VISUAL_BY_ID.panelStack.wells).toEqual([]);
    expect(s.stack!.panels.map((p) => p.title)).toEqual(['Panel 1', 'Panel 2']);
    expect(s.stack!.selector).toBe('horizontal');
    expect(s.stack!.active).toBe(s.stack!.panels[0].id);
  });

  it('holds its visuals apart from the canvas', () => {
    const { charts, p1, p2 } = board();
    expect(topCharts(charts).map((c) => c.id)).toEqual(['s1', 'f']);
    expect(chartsIn(charts, 's1', p1.id).map((c) => c.id)).toEqual(['a']);
    expect(chartsIn(charts, 's1', p2.id).map((c) => c.id)).toEqual(['b']);
  });

  it('a visual whose stack or panel is gone shows on the canvas, not lost', () => {
    const { charts } = board();
    const orphan = chart('card', 'o', { stack: 'gone', panel: 'x' });
    const lostPanel = chart('card', 'q', { stack: 's1', panel: 'nope' });
    expect(topCharts([...charts, orphan, lostPanel]).map((c) => c.id)).toEqual(['s1', 'f', 'o', 'q']);
  });

  it('removing a stack removes what is in its panels, and the filters forget them', () => {
    const { charts } = board();
    const withTarget = charts.map((c) => (c.id === 'f' ? { ...c, slicer: { ...c.slicer!, targets: ['a', 'b'] } } : c));
    const left = removeWithChildren(withTarget, 's1');
    expect(left.map((c) => c.id)).toEqual(['f']);
    expect(left[0].slicer!.targets).toEqual([]);
  });

  it('removing a panel removes its visuals and shows another panel', () => {
    const { charts, p1, p2 } = board();
    const left = removePanel(charts, 's1', p1.id);
    const s = left.find((c) => c.id === 's1')!;
    expect(s.stack!.panels.map((p) => p.id)).toEqual([p2.id]);
    expect(s.stack!.active).toBe(p2.id);
    expect(left.map((c) => c.id)).toEqual(['s1', 'b', 'f']);
  });

  it('a stack keeps at least one panel', () => {
    const { charts, p1, p2 } = board();
    const once = removePanel(charts, 's1', p1.id);
    expect(removePanel(once, 's1', p2.id)).toBe(once);
  });

  it('adds a panel with the next number and a new id', () => {
    const { stack } = board();
    const next = addPanel(stack);
    expect(next.stack!.panels.map((p) => p.title)).toEqual(['Panel 1', 'Panel 2', 'Panel 3']);
    expect(new Set(next.stack!.panels.map((p) => p.id)).size).toBe(3);
  });

  it('moves a visual into a panel, at its bottom, and back to the canvas', () => {
    const { charts, p2 } = board();
    const moved = moveToPanel(charts, 'f', { stack: 's1', panel: p2.id });
    const f = moved.find((c) => c.id === 'f')!;
    expect(f.parent).toEqual({ stack: 's1', panel: p2.id });
    const b = moved.find((c) => c.id === 'b')!;
    expect(f.layout.y).toBe(b.layout.y + b.layout.h);
    expect(f.layout.x).toBe(0);
    const back = moveToPanel(moved, 'f', null);
    expect(back.find((c) => c.id === 'f')!.parent).toBeUndefined();
  });

  it('never moves a stack into itself or into a stack inside it', () => {
    const { charts, p1 } = board();
    expect(moveToPanel(charts, 's1', { stack: 's1', panel: p1.id })).toBe(charts);
    const inner = chart('panelStack', 's2', { stack: 's1', panel: p1.id });
    const nested = [...charts, inner];
    expect(moveToPanel(nested, 's1', { stack: 's2', panel: inner.stack!.panels[0].id })).toBe(nested);
  });

  it('is saved and read back with its panels and the visuals in them', () => {
    const { charts, p1 } = board();
    const named = charts.map((c) => (c.id === 's1'
      ? { ...c, stack: { ...c.stack!, selector: 'vertical' as const, panels: c.stack!.panels.map((p, i) => ({ ...p, title: i ? 'Timelines' : 'Mapa', icon: (i ? 'gantt' : 'map') as 'gantt' | 'map' })) } }
      : c));
    const back = parseContent(serialize(named)).charts;
    const s = back.find((c) => c.id === 's1')!;
    expect(s.stack!.selector).toBe('vertical');
    expect(s.stack!.panels.map((p) => [p.title, p.icon])).toEqual([['Mapa', 'map'], ['Timelines', 'gantt']]);
    expect(back.find((c) => c.id === 'a')!.parent).toEqual({ stack: 's1', panel: p1.id });
    expect(back.find((c) => c.id === 'f')!.parent).toBeUndefined();
  });

  it('reads a broken stack as a usable one', () => {
    const text = JSON.stringify({ schema: 2, charts: [{ id: 's9', visual: 'panelStack', layout: { x: 0, y: 0, w: 12, h: 10 }, stack: { panels: [], selector: 'diagonal', active: 'x' } }] });
    const s = parseContent(text).charts[0];
    expect(s.stack!.panels.length).toBe(1);
    expect(s.stack!.selector).toBe('horizontal');
    expect(s.stack!.active).toBe(s.stack!.panels[0].id);
  });
});
