// The lane timeline (a Gantt over one day): rows of `/load` as bars, a lane per row of the Lane
// field (e.g. interrogator) under its group (e.g. well). Times are read as wall-clock times, as
// the database gives them: no time zone shifts.

import type { Row } from '../Schema/preview';
import type { ChartSpec } from './dashboards';
import type { ActiveFilter } from './filters';
import { normalizeName } from './maps';

export type BarKind = 'done' | 'scheduled' | 'running' | 'other';
export type Bar = { from: number; to: number; label: string; status: string; kind: BarKind; title: string };
export type Lane = { name: string; tags: string[]; bars: Bar[] };
export type LaneGroup = { name: string; details: string; lanes: Lane[] };
export type LaneModel = { day: string | null; groups: LaneGroup[]; statuses: { name: string; kind: BarKind }[] };

const DAY = 24 * 60;

/** A time as its day and minutes since midnight, as written (no time zone). */
export function wallClock(value: unknown): { day: string; minutes: number } | null {
  if (value === null || value === undefined) return null;
  const m = /^(\d{4}-\d{2}-\d{2})(?:[T ](\d{2}):(\d{2})(?::(\d{2}))?)?/.exec(String(value));
  if (!m) return null;
  const minutes = m[2] ? Number(m[2]) * 60 + Number(m[3]) + Number(m[4] ?? 0) / 60 : 0;
  return { day: m[1], minutes };
}

/** A bar's style from its status, in Portuguese or English. */
export function statusKind(status: string): BarKind {
  const s = normalizeName(status);
  if (/conclu|done|complete|finish|realizad/.test(s)) return 'done';
  if (/agend|schedul|planned|planej|reserv/.test(s)) return 'scheduled';
  if (/em aquisi|em andamento|running|in progress|ativa|active|acquir/.test(s)) return 'running';
  return 'other';
}

/** The day of a date filter on `field` (its first day), or null. */
export function dayOfFilter(active: ActiveFilter[], field: string | undefined): string | null {
  if (!field) return null;
  for (const a of active) {
    for (const f of a.filters) {
      if (f.member === field && f.operator === 'inDateRange' && Array.isArray(f.values) && f.values[0]) {
        return String(f.values[0]).slice(0, 10);
      }
    }
  }
  return null;
}

/** The hours marked along the axis: every 3 hours, every 2 at 2x, every hour at 4x and more. */
export function hourTicks(zoom: number): number[] {
  const step = zoom >= 4 ? 1 : zoom >= 2 ? 2 : 3;
  const out: number[] = [];
  for (let h = 0; h <= 24; h += step) out.push(h);
  return out;
}

/** The groups, lanes and bars of one day: `day` when given (a date filter), else `today` when
 * it has bars, else the first day with bars. A bar that crosses midnight is cut at it. */
export function laneModel(
  rows: Row[], chart: ChartSpec, label: (field: string, v: unknown) => string, day: string | null, today: string | null = null,
): LaneModel {
  const one = (w: keyof ChartSpec['wells']) => chart.wells[w]?.[0];
  const [group, lane, start, end, barLabel, status] = [one('group'), one('lane'), one('start'), one('end'), one('label'), one('status')];
  const details = chart.wells.groupDetails ?? [];
  const tags = chart.wells.tags ?? [];
  const text = (f: string | undefined, r: Row) => (f && r[f] !== null && r[f] !== undefined && r[f] !== '' ? label(f, r[f]) : '');
  if (!lane || !start || !end) return { day: null, groups: [], statuses: [] };
  const timed = rows
    .map((r) => ({ r, a: wallClock(r[start]), b: wallClock(r[end]) }))
    .filter((x) => x.a);
  const days = [...new Set(timed.map((x) => x.a!.day))].sort();
  const shown = day ?? (today && days.includes(today) ? today : days[0] ?? today);
  const groups: LaneGroup[] = [];
  const statuses: { name: string; kind: BarKind }[] = [];
  rows.forEach((r) => {
    const gName = text(group, r);
    let g = groups.find((x) => x.name === gName);
    if (!g) {
      g = { name: gName, details: details.map((d) => text(d, r)).filter(Boolean).join(' · '), lanes: [] };
      groups.push(g);
    }
    const lName = text(lane, r);
    let l = g.lanes.find((x) => x.name === lName);
    if (!l) {
      l = { name: lName, tags: tags.map((t) => text(t, r)).filter(Boolean), bars: [] };
      g.lanes.push(l);
    }
    const a = wallClock(r[start]);
    const b = wallClock(r[end]);
    if (!a || a.day !== shown) return;
    const to = !b ? a.minutes : b.day === a.day ? b.minutes : DAY;
    const st = text(status, r);
    const kind = statusKind(st);
    if (st && !statuses.some((x) => x.name === st)) statuses.push({ name: st, kind });
    const hhmm = (m: number) => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(Math.round(m % 60)).padStart(2, '0')}`;
    const name = text(barLabel, r);
    l.bars.push({
      from: a.minutes, to: Math.max(to, a.minutes), label: name, status: st, kind,
      title: [name || lName, `${hhmm(a.minutes)}–${hhmm(Math.max(to, a.minutes))}`, st].filter(Boolean).join(' · '),
    });
  });
  return { day: shown ?? null, groups, statuses };
}

/** Every bar a lane timeline can show in a day. */
export const LANE_QUERY_LIMIT = 20000;

/** A lane timeline's query asks one day: the day of a date filter on its start field (the
 * dashboard's filters are already in it), else `today`; any other visual's query is returned as it is. */
export function laneQuery<Q extends Record<string, any>>(query: Q, chart: ChartSpec, today: string): Q {
  if (chart.visual !== 'laneTimeline') return query;
  const start = chart.wells.start?.[0];
  const out: Record<string, any> = { ...query, limit: Math.max(query.limit ?? 0, LANE_QUERY_LIMIT) };
  const filters: any[] = query.filters ?? [];
  const hasDay = filters.some((f) => f.member === start && f.operator === 'inDateRange');
  if (start && !hasDay) out.filters = [...filters, { member: start, operator: 'inDateRange', values: [today, today] }];
  return out as Q;
}

const pad2 = (n: number) => String(n).padStart(2, '0');
/** A date's day on this computer's clock, as YYYY-MM-DD. */
export const localDay = (d: Date) => `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
