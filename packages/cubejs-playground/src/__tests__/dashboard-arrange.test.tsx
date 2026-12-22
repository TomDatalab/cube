// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';

import { newChart } from '../pages/Explorer/dashboards';
import { ContainerPicker } from '../pages/Explorer/Panes';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const at = (id: string, z: number) => ({ ...newChart('bar', {}, []), id, format: { ...newChart('bar', {}, []).format, z } });

describe('arranging a visual on its canvas', () => {
  async function show(onCharts: (c: any[]) => void) {
    const charts = [at('map', 0), at('list', 2)];
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    await act(async () => {
      root.render(createElement(ContainerPicker, { chart: charts[0] as any, charts: charts as any, readOnly: false, onCharts }));
    });
    return { host, done: () => { act(() => root.unmount()); host.remove(); } };
  }

  it('brings it to the front and sends it to the back', async () => {
    const onCharts = vi.fn();
    const { host, done } = await show(onCharts);
    await act(async () => { (host.querySelector('[data-testid="bring-to-front"]') as HTMLElement).click(); });
    expect(onCharts.mock.calls[0][0].map((c: any) => [c.id, c.format.z])).toEqual([['map', 3], ['list', 2]]);
    await act(async () => { (host.querySelector('[data-testid="send-to-back"]') as HTMLElement).click(); });
    expect(onCharts.mock.calls[1][0].map((c: any) => [c.id, c.format.z])).toEqual([['map', 0], ['list', 3]]);
    done();
  });

  it('picks its card: solid, see-through or none', async () => {
    const onCharts = vi.fn();
    const { host, done } = await show(onCharts);
    const solid = host.querySelector('[data-testid="card-style-solid"]')!;
    expect(solid.getAttribute('aria-pressed')).toBe('true');
    await act(async () => { (host.querySelector('[data-testid="card-style-none"]') as HTMLElement).click(); });
    expect(onCharts.mock.calls[0][0][0].format.card).toBe('none');
    done();
  });
});
