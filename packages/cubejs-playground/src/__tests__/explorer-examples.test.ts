import { describe, expect, it } from 'vitest';

import { parseFormat } from '../pages/Explorer/dashboards';
import { EXAMPLE_COUNT, EXAMPLES } from '../pages/Explorer/examples';
import { VISUAL_IDS } from '../pages/Explorer/visuals';

// The sidebar of recharts.github.io/en-US/examples, by category.
const SIDEBAR: Record<string, number> = {
  LineChart: 21, AreaChart: 13, BarChart: 27, ComposedChart: 7, ScatterChart: 9, PieChart: 10, RadarChart: 3,
  RadialBarChart: 3, TreeMap: 5, SunburstChart: 3, Tooltip: 2, Legend: 3, ResponsiveContainer: 3, XAxis: 3,
};

describe('the example gallery', () => {
  it('has every category and example of the recharts sidebar, in its order', () => {
    expect(EXAMPLES.map((g) => g.category)).toEqual(Object.keys(SIDEBAR));
    EXAMPLES.forEach((g) => expect(g.examples).toHaveLength(SIDEBAR[g.category]));
    expect(EXAMPLE_COUNT).toBe(112);
    expect(EXAMPLES.find((g) => g.category === 'XAxis')!.examples.map((x) => x.name)).toEqual(['Multiple X Axes', 'Automatic X Axis Height', 'Tick Interval']);
  });

  it('maps each example to a visual and Format options that exist', () => {
    EXAMPLES.flatMap((g) => g.examples).forEach((x) => {
      expect(VISUAL_IDS).toContain(x.visual);
      const parsed = parseFormat(x.format ?? {});
      Object.entries(x.format ?? {}).forEach(([k, v]) => expect([x.name, k, (parsed as any)[k]]).toEqual([x.name, k, v]));
    });
  });

  it('names are unique within a category', () => {
    EXAMPLES.forEach((g) => expect(new Set(g.examples.map((x) => x.name)).size).toBe(g.examples.length));
  });
});
