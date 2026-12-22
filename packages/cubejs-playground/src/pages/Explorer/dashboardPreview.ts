// The real thumbnail of a dashboard: its charts where they are on its 12-column grid, scaled into
// a sheet, the top of it when the dashboard is taller (as a file manager previews a document).
// The charts come from each dashboard's content, fetched once per version and kept.

import { useEffect, useState } from 'react';

import { ChartSpec, DashboardSummary, getDashboard, GRID_COLUMNS } from './dashboards';

// A grid row against a column on a typical 1200px canvas (32px rows and a 10px margin against
// 100px columns): the preview keeps the dashboard's proportions.
const ROW_PER_COLUMN = 0.42;
// The gap between charts, in the preview's units (its width is 100).
const GAP = 1.2;

export type PreviewBox = { id: string; x: number; y: number; w: number; h: number; chart: ChartSpec };

/** The charts as boxes in a 100 × `height` sheet, top first; what falls below is cut off. */
export function previewBoxes(charts: ChartSpec[], height: number): PreviewBox[] {
  const col = 100 / GRID_COLUMNS;
  const row = col * ROW_PER_COLUMN;
  return charts
    .map((chart) => {
      const { x, y, w, h } = chart.layout;
      return {
        id: chart.id,
        x: x * col + GAP / 2,
        y: y * row + GAP / 2,
        w: Math.max(0.5, w * col - GAP),
        h: Math.max(0.5, h * row - GAP),
        chart,
      };
    })
    .filter((b) => b.y < height)
    .map((b) => ({ ...b, h: Math.min(b.h, height - b.y) }))
    .sort((a, b) => a.y - b.y || a.x - b.x);
}

// Charts by `id@version`: a saved dashboard gets a new version, so a new thumbnail.
const cache = new Map<string, ChartSpec[] | 'error'>();
const pending = new Map<string, Promise<void>>();
const keyOf = (d: Pick<DashboardSummary, 'id' | 'version'>) => `${d.id}@${d.version}`;

// Every mounted panel, told when a dashboard's charts arrive.
const listeners = new Set<() => void>();
// At most this many dashboards are fetched at once.
const PARALLEL = 4;
const queue: { basePath: string; d: DashboardSummary }[] = [];
let running = 0;

function pump() {
  while (running < PARALLEL && queue.length) {
    const { basePath, d } = queue.shift()!;
    const key = keyOf(d);
    running += 1;
    const job = getDashboard(basePath, d.id)
      .then(({ dashboard }) => { cache.set(key, dashboard.charts); })
      .catch(() => { cache.set(key, 'error'); })
      .finally(() => {
        running -= 1;
        pending.delete(key);
        listeners.forEach((l) => l());
        pump();
      });
    pending.set(key, job);
  }
}

/** The charts of each dashboard (by id) once fetched, 'error' when it could not be read; only
 * while `enabled` (the views that show thumbnails). */
export function useDashboardCharts(
  basePath: string, dashboards: DashboardSummary[], enabled: boolean,
): Map<string, ChartSpec[] | 'error'> {
  const [, setTick] = useState(0);
  const wanted = enabled ? dashboards : [];
  const signature = wanted.map(keyOf).join(',');

  useEffect(() => {
    const listener = () => setTick((t) => t + 1);
    listeners.add(listener);
    return () => { listeners.delete(listener); };
  }, []);

  useEffect(() => {
    wanted.forEach((d) => {
      const key = keyOf(d);
      if (!cache.has(key) && !pending.has(key) && !queue.some((q) => keyOf(q.d) === key)) queue.push({ basePath, d });
    });
    pump();
    // `signature` names the dashboards and versions wanted.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [basePath, signature]);

  const out = new Map<string, ChartSpec[] | 'error'>();
  wanted.forEach((d) => {
    const v = cache.get(keyOf(d));
    if (v) out.set(d.id, v);
  });
  return out;
}

/** For tests: forget every fetched thumbnail. */
export function clearPreviewCache() {
  cache.clear();
  pending.clear();
  queue.length = 0;
}
