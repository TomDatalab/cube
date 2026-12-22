import { describe, expect, it } from 'vitest';

import { fitRowHeight, layoutRows } from '../pages/Explorer/dashboards';

describe('a dashboard on the whole screen', () => {
  it('counts the rows its visuals take on the canvas (nested ones are inside their stack)', () => {
    const at = (y: number, h: number, parent?: object) => ({ id: `${y}`, layout: { x: 0, y, w: 4, h }, parent }) as any;
    expect(layoutRows([at(0, 30), at(5, 22, { stack: 's', panel: 'p' })])).toBe(30);
    expect(layoutRows([at(0, 8), at(8, 10)])).toBe(18);
    expect(layoutRows([])).toBe(0);
  });

  it('sizes its rows to fill the height of the screen, down to half the usual height', () => {
    // 30 rows and 31 gaps of 12px on 1000px: (1000 - 372) / 30
    expect(fitRowHeight(30, 1000, 12, 32)).toBeCloseTo((1000 - 372) / 30);
    expect(fitRowHeight(10, 1000, 12, 32)).toBeCloseTo((1000 - 132) / 10);
    // On a screen too short, the rows stop at half and the screen scrolls.
    expect(fitRowHeight(60, 800, 12, 32)).toBe(16);
    expect(fitRowHeight(0, 1000, 12, 32)).toBe(32);
  });

  it('does not grow rows past three times the usual height', () => {
    expect(fitRowHeight(2, 2000, 12, 32)).toBe(96);
  });
});
