// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it } from 'vitest';

import { DashboardPage } from '../pages/Dashboard/DashboardPage';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

describe('DashboardPage', () => {
  it('shows its title and an empty state', () => {
    const host = document.createElement('div');
    const root = createRoot(host);
    act(() => root.render(createElement(DashboardPage)));

    expect(host.querySelector('h1')?.textContent).toBe('Dashboard');
    expect(host.querySelector('[data-testid="dashboard-empty"]')).not.toBeNull();

    act(() => root.unmount());
  });
});
