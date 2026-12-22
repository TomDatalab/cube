// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi } from 'vitest';

import { VisualBoundary } from '../pages/Explorer/ChartView';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

function Boom({ fail }: { fail: boolean }) {
  if (fail) throw new Error('WebGL2 is required to display this map');
  return createElement('span', { 'data-testid': 'fine' }, 'drawn');
}

describe('a visual that fails to draw', () => {
  it('shows its error in its own card, leaves the page standing, and draws again when it changes', async () => {
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => {});
    const host = document.createElement('div');
    document.body.appendChild(host);
    const root = createRoot(host);
    const page = (fail: boolean, key: string) => createElement('div', { 'data-testid': 'page' },
      createElement('p', null, 'other visual'),
      createElement(VisualBoundary, { resetKey: key }, createElement(Boom, { fail })));
    await act(async () => { root.render(page(true, 'a')); });
    expect(host.querySelector('[data-testid="page"]')!.textContent).toContain('other visual');
    const alert = host.querySelector('[data-testid="chart-error"]')!;
    expect(alert.getAttribute('role')).toBe('alert');
    expect(alert.textContent).toContain('WebGL2 is required');
    await act(async () => { root.render(page(false, 'b')); });
    expect(host.querySelector('[data-testid="chart-error"]')).toBeNull();
    expect(host.querySelector('[data-testid="fine"]')).not.toBeNull();
    act(() => root.unmount());
    host.remove();
    quiet.mockRestore();
  });
});
