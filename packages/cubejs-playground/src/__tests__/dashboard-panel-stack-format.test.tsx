// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { containerOptions, newChart, shiftPanel, updatePanel } from '../pages/Explorer/dashboards';
import { StackFormat } from '../pages/Explorer/Panes';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

function board() {
  const s1 = { ...newChart('panelStack', {}, []), id: 's1', title: 'Telas' };
  const [p1, p2] = s1.stack!.panels;
  const inner = { ...newChart('panelStack', {}, []), id: 's2', title: 'Detalhe', parent: { stack: 's1', panel: p1.id } };
  const bar = { ...newChart('column', {}, []), id: 'c1', title: 'Barras', parent: { stack: 's1', panel: p2.id } };
  const top = { ...newChart('column', {}, []), id: 'c2', title: 'Solta' };
  return { charts: [s1, inner, bar, top], s1, p1, p2 };
}

describe('panel stack editing helpers', () => {
  it('renames a panel and sets its icon', () => {
    const { s1, p2 } = board();
    const next = updatePanel(s1, p2.id, { title: 'Timelines', icon: 'gantt' });
    expect(next.stack!.panels[1]).toMatchObject({ id: p2.id, title: 'Timelines', icon: 'gantt' });
    expect(next.stack!.panels[0].title).toBe('Panel 1');
  });

  it('moves a panel up and down, not past the ends', () => {
    const { s1, p1, p2 } = board();
    expect(shiftPanel(s1, p2.id, -1).stack!.panels.map((p) => p.id)).toEqual([p2.id, p1.id]);
    expect(shiftPanel(s1, p1.id, -1).stack!.panels.map((p) => p.id)).toEqual([p1.id, p2.id]);
    expect(shiftPanel(s1, p2.id, 1).stack!.panels.map((p) => p.id)).toEqual([p1.id, p2.id]);
  });

  it('offers the canvas and every panel, never the visual itself or a stack inside it', () => {
    const { charts, p1, p2 } = board();
    const forBar = containerOptions(charts, 'c1').map((o) => o.label);
    expect(forBar).toEqual(['Canvas', 'Telas › Panel 1', 'Telas › Panel 2', 'Detalhe › Panel 1', 'Detalhe › Panel 2']);
    const forOuter = containerOptions(charts, 's1').map((o) => o.label);
    expect(forOuter).toEqual(['Canvas']);
    const forInner = containerOptions(charts, 's2');
    expect(forInner.map((o) => o.ref)).toEqual([null, { stack: 's1', panel: p1.id }, { stack: 's1', panel: p2.id }]);
  });
});

describe('the Format of a panel stack', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });
  const show = (props: any) => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root.render(createElement(StackFormat, props)));
  };

  it('adds, renames and removes panels', () => {
    const { charts, s1, p2 } = board();
    const onChange = vi.fn();
    const onCharts = vi.fn();
    show({ chart: s1, charts, readOnly: false, onChange, onCharts });
    const rows = host.querySelectorAll('[data-testid="stack-panel-row"]');
    expect(rows).toHaveLength(2);

    act(() => (host.querySelector('[data-testid="stack-add-panel"]') as HTMLButtonElement).click());
    expect(onChange.mock.calls[0][0].stack.panels).toHaveLength(3);

    const name = rows[1].querySelector('input') as HTMLInputElement;
    act(() => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      set.call(name, 'Timelines');
      name.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(onChange.mock.calls.at(-1)![0].stack.panels[1].title).toBe('Timelines');

    act(() => (rows[1].querySelector('[data-testid="stack-remove-panel"]') as HTMLButtonElement).click());
    const left = onCharts.mock.calls[0][0];
    expect(left.find((c: any) => c.id === 's1').stack.panels.map((p: any) => p.id)).not.toContain(p2.id);
    expect(left.find((c: any) => c.id === 'c1')).toBeUndefined();
  });

  it('keeps the last panel', () => {
    const { s1 } = board();
    const one = { ...s1, stack: { ...s1.stack!, panels: [s1.stack!.panels[0]] } };
    show({ chart: one, charts: [one], readOnly: false, onChange: vi.fn(), onCharts: vi.fn() });
    expect((host.querySelector('[data-testid="stack-remove-panel"]') as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('a panel stack in the XML export', () => {
  it('keeps its panels and the visuals in them', async () => {
    const { dashboardXml, parseDashboardXml } = await import('../pages/Explorer/xml');
    const { charts, p2 } = board();
    const named = charts.map((c) => (c.id === 's1'
      ? updatePanel({ ...c, stack: { ...c.stack!, selector: 'vertical' as const, active: p2.id } }, p2.id, { title: 'Timelines & Gantt', icon: 'gantt' })
      : c));
    const back = parseDashboardXml(dashboardXml({ name: 'Telas', charts: named, settings: { sync: true, sources: [] } })).charts;
    const s = back.find((c) => c.id === 's1')!;
    // Each panel comes back with its layout (grid unless saved as free).
    expect(s.stack).toEqual({ ...named[0].stack, panels: named[0].stack!.panels.map((p) => ({ ...p, layout: 'grid' })) });
    expect(back.find((c) => c.id === 'c1')!.parent).toEqual({ stack: 's1', panel: p2.id });
    expect(back.find((c) => c.id === 'c2')!.parent).toBeUndefined();
  });
});
