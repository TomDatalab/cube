// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { defaultElement } from '../pages/Explorer/dashboards';
import { EffectText } from '../pages/Explorer/elements';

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

  it('runs a ticker with two copies, the speed and the direction', () => {
    draw({ effect: 'ticker', speed: 'fast', direction: 'right' });
    const run = host.querySelector('.dashboard-ticker') as HTMLElement;
    expect(run.children).toHaveLength(2);
    expect(run.style.animationDuration).toBe('8s');
    expect(run.style.animationDirection).toBe('reverse');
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
