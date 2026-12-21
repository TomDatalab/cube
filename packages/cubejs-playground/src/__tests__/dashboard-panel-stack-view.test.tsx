// @vitest-environment jsdom
import { createElement, act, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it } from 'vitest';

import { newChart } from '../pages/Explorer/dashboards';
import { PanelStackView, shownPanel } from '../pages/Explorer/panelStack';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

function stack(selector: 'horizontal' | 'vertical' | 'none') {
  const c = newChart('panelStack', {}, []);
  const panels = c.stack!.panels.map((p, i) => ({ ...p, title: i ? 'Timelines' : 'Mapa', icon: (i ? 'gantt' : 'map') as any }));
  return { ...c, id: 's1', stack: { ...c.stack!, panels, selector } };
}

function Host({ chart }: { chart: any }) {
  const [picked, setPicked] = useState<string | undefined>();
  return createElement(PanelStackView, {
    chart, shown: shownPanel(chart, picked), onShow: setPicked, children: (id: string) => createElement('p', { 'data-testid': 'body' }, `visuals of ${id}`),
  });
}

describe('a panel stack on the canvas', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });
  const show = (chart: any) => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root.render(createElement(Host, { chart })));
  };

  it('shows one panel at a time, picked in the tabs', () => {
    const chart = stack('horizontal');
    const [p1, p2] = chart.stack.panels;
    show(chart);
    const tabs = Array.from(host.querySelectorAll('[data-testid="stack-tab"]')) as HTMLElement[];
    expect(tabs.map((t) => t.textContent)).toEqual(['Mapa', 'Timelines']);
    expect(tabs[0].getAttribute('aria-selected')).toBe('true');
    expect(host.querySelector('[data-testid="body"]')!.textContent).toBe(`visuals of ${p1.id}`);
    act(() => tabs[1].click());
    expect(host.querySelector('[data-testid="body"]')!.textContent).toBe(`visuals of ${p2.id}`);
    expect(tabs[1].getAttribute('aria-selected')).toBe('true');
    expect(host.querySelector('[role="tablist"]')!.getAttribute('aria-orientation')).toBe('horizontal');
  });

  it('a vertical selector is a rail beside the panel, with the icons', () => {
    show(stack('vertical'));
    expect(host.querySelector('[role="tablist"]')!.getAttribute('aria-orientation')).toBe('vertical');
    expect(host.querySelectorAll('[data-testid="stack-tab"] svg').length).toBe(2);
  });

  it('with no selector, only the default panel shows', () => {
    const chart = stack('none');
    const p2 = chart.stack.panels[1];
    show({ ...chart, stack: { ...chart.stack, active: p2.id } });
    expect(host.querySelector('[role="tablist"]')).toBeNull();
    expect(host.querySelector('[data-testid="body"]')!.textContent).toBe(`visuals of ${p2.id}`);
  });

  it('a pick that no longer exists falls back to the default panel', () => {
    const chart = stack('horizontal');
    expect(shownPanel(chart, 'gone')).toBe(chart.stack.panels[0].id);
  });
});
