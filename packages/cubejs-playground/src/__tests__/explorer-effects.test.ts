// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { defaultElement } from '../pages/Explorer/dashboards';
import { EffectText, tickerRun } from '../pages/Explorer/elements';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

describe('text effects', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  const draw = (patch: Partial<ReturnType<typeof defaultElement>>) => act(() => root.render(createElement(EffectText, { e: { ...defaultElement(), text: 'Sales up 12%', ...patch }, style: {} })));

  beforeEach(() => {
    host = document.createElement('div');
    root = createRoot(host);
  });
  afterEach(() => {
    act(() => root.unmount());
    vi.useRealTimers();
  });

  it('runs a ticker across the whole box: in at one edge, out past the other, at a steady speed', () => {
    // To the left: from the right edge of a 500px box until the 200px text is gone.
    expect(tickerRun(500, 200, 'normal', 'left')).toEqual({ from: 500, to: -200, seconds: 700 / 80 });
    expect(tickerRun(500, 200, 'normal', 'right')).toEqual({ from: -200, to: 500, seconds: 700 / 80 });
    // A wider box: a longer way at the same speed, still from its edge.
    expect(tickerRun(900, 200, 'fast', 'left')).toEqual({ from: 900, to: -200, seconds: 1100 / 160 });
    // Before the box is measured it still moves.
    expect(tickerRun(0, 0, 'slow', 'left').seconds).toBeGreaterThan(0);
  });

  it('draws the ticker once, its run in CSS variables', () => {
    draw({ effect: 'ticker', speed: 'fast', direction: 'right' });
    const run = host.querySelector('.dashboard-ticker') as HTMLElement;
    expect(run.textContent).toBe('Sales up 12%');
    expect(run.style.getPropertyValue('--ticker-from')).toMatch(/px$/);
    expect(run.style.getPropertyValue('--ticker-to')).toMatch(/px$/);
    expect(run.style.animationDuration).toMatch(/s$/);
  });

  it('types the text out', () => {
    vi.useFakeTimers();
    draw({ effect: 'typewriter', speed: 'fast' });
    expect(host.textContent).toBe('|');
    act(() => {
      vi.advanceTimersByTime(25 * 5);
    });
    expect(host.textContent).toBe('Sales|');
    act(() => {
      vi.advanceTimersByTime(25 * 20);
    });
    expect(host.textContent).toBe('Sales up 12%|');
  });

  it.each(['fadeIn', 'slideUp', 'pulse', 'shimmer', 'glow'] as const)('%s animates the text', (effect) => {
    draw({ effect, speed: 'slow' });
    const el = host.querySelector(`.dashboard-fx-${effect}`) as HTMLElement;
    expect(el.textContent).toBe('Sales up 12%');
    expect(el.style.animationDuration).toBe('2.4s');
  });

  it('shows the plain text with no effect', () => {
    draw({ effect: 'none' });
    expect(host.innerHTML).toBe('Sales up 12%');
  });
});
