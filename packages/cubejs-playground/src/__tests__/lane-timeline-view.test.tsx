// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it } from 'vitest';

import { newChart } from '../pages/Explorer/dashboards';
import LaneTimeline from '../pages/Explorer/LaneTimeline';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const look = { kind: () => 'dimension' as any, title: (f: string) => f.split('.').pop()!, type: () => 'string' };
const chart = {
  ...newChart('laneTimeline', {}, []),
  wells: {
    group: ['A.poco'], groupDetails: ['A.unidade'], lane: ['A.int'], tags: ['A.tec'], start: ['A.inicio'], end: ['A.fim'], label: ['A.tec'], status: ['A.status'],
  },
};
const rows = [
  { 'A.poco': 'PO-7401', 'A.unidade': 'P-74', 'A.int': 'INT-7401-DAS', 'A.tec': 'DAS', 'A.inicio': '2026-12-19T06:00:00.000', 'A.fim': '2026-12-19T12:00:00.000', 'A.status': 'Concluída' },
  { 'A.poco': 'PO-7401', 'A.unidade': 'P-74', 'A.int': 'INT-7401-DTS', 'A.tec': 'DTS', 'A.inicio': '2026-12-19T18:00:00.000', 'A.fim': '2026-12-19T21:00:00.000', 'A.status': 'Agendada' },
  { 'A.poco': 'PO-7402', 'A.unidade': 'P-74', 'A.int': 'INT-7402-DAS', 'A.tec': 'DAS', 'A.inicio': '2026-12-19T00:00:00.000', 'A.fim': '2026-12-19T01:00:00.000', 'A.status': 'Em aquisição' },
];

describe('the lane timeline on the canvas', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  async function show() {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    await act(async () => { root.render(createElement(LaneTimeline, { chart: chart as any, rows: rows as any, look: look as any })); });
  }

  it('draws each group with its lanes, and each bar at its hours in its status style', async () => {
    await show();
    const groups = Array.from(host.querySelectorAll('[data-testid="lane-group"]'));
    expect(groups.map((g) => g.querySelector('[data-testid="lane-group-name"]')!.textContent)).toEqual(['PO-7401', 'PO-7402']);
    expect(groups[0].textContent).toContain('2 lanes');
    expect(groups[0].textContent).toContain('P-74');
    expect(Array.from(host.querySelectorAll('[data-testid="lane-name"]')).map((l) => l.textContent)).toEqual(['INT-7401-DAS', 'INT-7401-DTS', 'INT-7402-DAS']);
    const bars = Array.from(host.querySelectorAll('[data-testid="lane-bar"]')) as HTMLElement[];
    expect(bars.map((b) => [b.style.left, b.style.width, b.dataset.kind, b.textContent])).toEqual([
      ['25%', '25%', 'done', 'DAS'], ['75%', '12.5%', 'scheduled', 'DTS'], ['0%', `${(60 / 1440) * 100}%`, 'running', 'DAS'],
    ]);
    expect(Array.from(host.querySelectorAll('[data-testid="lane-legend-item"]')).map((l) => l.textContent)).toEqual(['Concluída', 'Agendada', 'Em aquisição']);
    expect(host.querySelector('[data-testid="lane-day"]')!.textContent).toContain('2026-12-19');
  });

  it('collapses a group, and expands or collapses them all', async () => {
    await show();
    const lanes = () => host.querySelectorAll('[data-testid="lane-name"]').length;
    await act(async () => { (host.querySelector('[data-testid="lane-group-toggle"]') as HTMLElement).click(); });
    expect(lanes()).toBe(1);
    await act(async () => { (host.querySelector('[data-testid="lane-expand-all"]') as HTMLElement).click(); });
    expect(lanes()).toBe(3);
    await act(async () => { (host.querySelector('[data-testid="lane-collapse-all"]') as HTMLElement).click(); });
    expect(lanes()).toBe(0);
  });

  it('zooms in and out, widening the track', async () => {
    await show();
    const track = () => (host.querySelector('[data-testid="lane-canvas"]') as HTMLElement).style.width;
    expect(track()).toBe('100%');
    await act(async () => { (host.querySelector('[data-testid="lane-zoom-in"]') as HTMLElement).click(); });
    expect(track()).toBe('200%');
    expect(host.querySelector('[data-testid="lane-zoom"]')!.textContent).toBe('2×');
    await act(async () => { (host.querySelector('[data-testid="lane-zoom-out"]') as HTMLElement).click(); });
    expect(track()).toBe('100%');
  });
});
