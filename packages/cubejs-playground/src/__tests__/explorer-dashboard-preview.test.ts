import { describe, expect, it } from 'vitest';

import type { ChartSpec } from '../pages/Explorer/dashboards';
import { previewBoxes } from '../pages/Explorer/dashboardPreview';

const chart = (id: string, x: number, y: number, w: number, h: number): ChartSpec => ({ id, visual: 'column', layout: { x, y, w, h } } as any);

describe('dashboard thumbnails', () => {
  it('places the charts as on the 12-column grid, keeping its proportions', () => {
    const [left, right] = previewBoxes([chart('b', 6, 0, 6, 8), chart('a', 0, 0, 6, 8)], 100);
    // Top first, left to right.
    expect([left.id, right.id]).toEqual(['a', 'b']);
    expect(left.x).toBeCloseTo(0.6);
    expect(right.x).toBeCloseTo(50.6);
    expect(left.w).toBeCloseTo(48.8);
    // 8 rows at 0.42 of a column (8.33) each, less the gap.
    expect(left.h).toBeCloseTo(8 * (100 / 12) * 0.42 - 1.2);
  });

  it('shows the top of a tall dashboard: charts below the sheet are cut off', () => {
    const boxes = previewBoxes([chart('top', 0, 0, 12, 10), chart('mid', 0, 18, 12, 10), chart('far', 0, 40, 12, 10)], 72);
    expect(boxes.map((b) => b.id)).toEqual(['top', 'mid']);
    const mid = boxes[1];
    expect(mid.y + mid.h).toBeCloseTo(72);
  });

  it('draws nothing for an empty dashboard', () => {
    expect(previewBoxes([], 72)).toEqual([]);
  });
});
