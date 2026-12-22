// Dashboard filters (slicers): a selection as Cube query filters, which queries it reaches (the
// same cube, or a cube joined to it), the options a filter offers, and its tree.

import type { Row } from '../Schema/preview';
import {
  ChartSpec, DateRange, MemberKind, Selection, toCubeQuery,
} from './dashboards';
import { isFilter } from './visuals';
import { assetIconKind } from './maps';
import type { AssetIcon } from './maps';

export type CubeFilter = Record<string, any>;
// A cube's join group (`connectedComponent` of `/v1/meta`; views have none) and its fields.
export type JoinInfo = { name: string; component?: number; dimensions?: { name: string }[]; timeDimensions?: { name: string }[] };
// A filter's selection as Cube filters, on its field (`member`) and its cube; `byName`: a query that
// cannot join it is filtered on its own fields of the same names.
export type ActiveFilter = {
  id: string; cube: string; member: string; filters: CubeFilter[]; byName?: boolean;
  // The visuals it narrows; none: every visual that joins it.
  targets?: string[];
};

/** Whether a filter narrows the visual `chartId` (any query without one: a filter on every visual). */
const narrows = (a: ActiveFilter, chartId?: string) => !a.targets || !chartId || a.targets.includes(chartId);
// Whether a query on `cubes` can join `cube` (the server's joins have a direction, which `/meta`
// does not tell: the dashboard asks the server once per pair).
export type Joined = (cubes: string[], cube: string) => boolean;

export const OPTION_LIMIT = 500;

const cubeOf = (member: string) => member.split('.')[0];
const pad = (n: number) => String(n).padStart(2, '0');
const day = (d: Date) => `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;

/** A period's first and last local day, or null for all time. */
export function periodRange(preset: DateRange, today: Date = new Date()): [string, string] | null {
  const end = day(today);
  const back = (days: number) => day(new Date(today.getFullYear(), today.getMonth(), today.getDate() - days));
  switch (preset) {
    case 'Today': return [end, end];
    case 'Last 7 days': return [back(6), end];
    case 'Last 30 days': return [back(29), end];
    case 'Last 12 months': return [day(new Date(today.getFullYear() - 1, today.getMonth(), today.getDate() + 1)), end];
    case 'This year': return [`${today.getFullYear()}-01-01`, `${today.getFullYear()}-12-31`];
    default: return null;
  }
}

const equals = (member: string, values: string[]): CubeFilter => ({ member, operator: 'equals', values });

/** The filter's field (a tree: its levels, top first). */
export const slicerFields = (chart: ChartSpec): string[] => chart.wells.levels ?? chart.wells.field ?? [];

/** The Cube filters of a filter's selection; none while nothing is chosen. */
export function selectionFilters(chart: ChartSpec, sel: Selection | undefined | null, today: Date = new Date()): CubeFilter[] {
  const fields = slicerFields(chart);
  const field = fields[0];
  if (!sel || !field) return [];
  switch (chart.visual) {
    case 'slicerDropdown':
    case 'slicerButtons':
    case 'slicerBars':
    case 'slicerList':
    case 'slicerToggle':
      return sel.values?.length ? [equals(field, sel.values)] : [];
    case 'slicerTree':
    case 'slicerTreeDropdown': {
      const paths = (sel.paths ?? []).filter((p) => p.length && p.length <= fields.length);
      if (!paths.length) return [];
      // The whole top-level nodes in one list, the deeper ones as their path.
      const tops = paths.filter((p) => p.length === 1).map((p) => p[0]);
      const parts: CubeFilter[] = [
        ...(tops.length ? [equals(field, tops)] : []),
        ...paths.filter((p) => p.length > 1).map((p) => ({ and: p.map((v, i) => equals(fields[i], [v])) })),
      ];
      return parts.length === 1 ? [parts[0]] : [{ or: parts }];
    }
    case 'slicerDate':
      return sel.from ? [{ member: field, operator: 'inDateRange', values: [sel.from, sel.from] }] : [];
    case 'slicerDateRange':
      if (sel.from && sel.to) return [{ member: field, operator: 'inDateRange', values: [sel.from, sel.to] }];
      if (sel.from) return [{ member: field, operator: 'afterOrOnDate', values: [sel.from] }];
      if (sel.to) return [{ member: field, operator: 'beforeOrOnDate', values: [sel.to] }];
      return [];
    case 'slicerPeriod': {
      const range = sel.preset ? periodRange(sel.preset, today) : null;
      return range ? [{ member: field, operator: 'inDateRange', values: range }] : [];
    }
    case 'slicerSlider':
      return [
        ...(sel.from != null && sel.from !== '' ? [{ member: field, operator: 'gte', values: [sel.from] }] : []),
        ...(sel.to != null && sel.to !== '' ? [{ member: field, operator: 'lte', values: [sel.to] }] : []),
      ];
    case 'slicerSearch': {
      const text = sel.text?.trim();
      return text ? [{ member: field, operator: 'contains', values: [text] }] : [];
    }
    default:
      return [];
  }
}

/** The dashboard's filters that have a selection. */
export function activeFilters(charts: ChartSpec[], selections: Record<string, Selection | undefined>, today: Date = new Date()): ActiveFilter[] {
  return charts
    .filter((c) => isFilter(c.visual) && slicerFields(c).length)
    .map((c) => ({
      id: c.id,
      cube: cubeOf(slicerFields(c)[0]),
      member: slicerFields(c)[0],
      filters: selectionFilters(c, selections[c.id], today),
      ...(c.slicer?.byName ? { byName: true } : {}),
      ...(c.slicer?.targets?.length ? { targets: c.slicer.targets } : {}),
    }))
    .filter((a) => a.filters.length);
}

/** The cubes a query asks about. */
export function queryCubes(query: Record<string, any>): string[] {
  const members = [
    ...(query.measures ?? []), ...(query.dimensions ?? []),
    ...(query.timeDimensions ?? []).map((t: any) => t.dimension),
  ].filter((m): m is string => typeof m === 'string');
  return [...new Set(members.map(cubeOf))];
}

/** Whether a filter on `cube` can narrow a query on `cubes`: the same cube, or one joined to it. */
export function reaches(cube: string, cubes: string[], meta: JoinInfo[] | null): boolean {
  const component = (name: string) => meta?.find((c) => c.name === name)?.component;
  const own = component(cube);
  return cubes.some((c) => c === cube || (own !== undefined && component(c) === own));
}

const short = (member: string) => member.slice(member.indexOf('.') + 1);

/** A query cube's field named like `member`, if one has it. */
function namesake(member: string, cubes: string[], meta: JoinInfo[] | null): string | undefined {
  for (const cube of cubes) {
    const c = meta?.find((x) => x.name === cube);
    const name = `${cube}.${short(member)}`;
    if ([...(c?.dimensions ?? []), ...(c?.timeDimensions ?? [])].some((d) => d.name === name)) return name;
  }
  return undefined;
}

/** The filters on the query's own fields of the same names; null unless each one has its namesake. */
export function renamed(filters: CubeFilter[], cubes: string[], meta: JoinInfo[] | null): CubeFilter[] | null {
  let ok = true;
  const walk = (f: CubeFilter): CubeFilter => {
    if (f.or) return { or: f.or.map(walk) };
    if (f.and) return { and: f.and.map(walk) };
    const to = namesake(f.member, cubes, meta);
    if (!to) ok = false;
    return { ...f, member: to ?? f.member };
  };
  const out = filters.map(walk);
  return ok ? out : null;
}

/** The pairs a query needs the server to confirm before its filters apply: the filters on another
 * cube of the same join group. */
export function joinsToCheck(
  query: Record<string, any>, active: ActiveFilter[], meta: JoinInfo[] | null, except?: string, chartId?: string,
): { cubes: string[]; cube: string; member: string }[] {
  const cubes = queryCubes(query);
  return active
    .filter((a) => a.id !== except && narrows(a, chartId) && !cubes.includes(a.cube) && reaches(a.cube, cubes, meta))
    .map((a) => ({ cubes, cube: a.cube, member: a.member }));
}

export const joinKey = (cubes: string[], cube: string) => `${[...cubes].sort().join(',')}>${cube}`;

/** One row of the query's cubes joined to `member`'s cube: it fails when there is no join path. */
export function probeQuery(cubes: string[], member: string, memberOf: (cube: string) => { name: string; measure: boolean } | undefined): Record<string, any> | null {
  const members = cubes.map(memberOf);
  if (members.some((m) => !m)) return null;
  const dimensions = members.filter((m) => !m!.measure).map((m) => m!.name);
  const measures = members.filter((m) => m!.measure).map((m) => m!.name);
  return {
    ...(dimensions.length ? { dimensions } : {}), ...(measures.length ? { measures } : {}), filters: [{ member, operator: 'set' }], limit: 1,
  };
}

/** The query with the filters that reach it (all but `except`, a filter's own): on its cubes, or,
 * on another cube, joined to them (`joined`, else the same join group). */
export function applyFilters<Q extends Record<string, any>>(
  query: Q, active: ActiveFilter[], meta: JoinInfo[] | null, except?: string, joined?: Joined, chartId?: string,
): Q & { filters?: CubeFilter[] } {
  const cubes = queryCubes(query);
  const reach = (a: ActiveFilter) => cubes.includes(a.cube) || (reaches(a.cube, cubes, meta) && (!joined || joined(cubes, a.cube)));
  const extra = active.filter((a) => a.id !== except && narrows(a, chartId)).flatMap((a) => {
    if (reach(a)) return a.filters;
    return (a.byName && renamed(a.filters, cubes, meta)) || [];
  });
  return extra.length ? { ...query, filters: [...(query.filters ?? []), ...extra] } : query;
}

/** How many of the dashboard's visuals a filter narrows, and how many it cannot reach. */
export function reachCount(
  filter: ChartSpec, charts: ChartSpec[], meta: JoinInfo[] | null, kindOf: (f: string) => MemberKind | undefined, joined?: Joined,
): { reached: number; missed: number } {
  const field = slicerFields(filter)[0];
  const out = { reached: 0, missed: 0 };
  if (!field) return out;
  const cube = cubeOf(field);
  const targets = filter.slicer?.targets ?? [];
  charts.forEach((c) => {
    if (targets.length && !targets.includes(c.id)) return;
    const q = toCubeQuery(c, kindOf);
    if (!q) return;
    const cubes = queryCubes(q);
    if (cubes.includes(cube) || (reaches(cube, cubes, meta) && (!joined || joined(cubes, cube)))) out.reached += 1;
    else if (filter.slicer?.byName && namesake(field, cubes, meta)) out.reached += 1;
    else out.missed += 1;
  });
  return out;
}

/** The values a list or tree filter offers, narrowed by the other filters. */
export function optionsQuery(filter: ChartSpec, active: ActiveFilter[], meta: JoinInfo[] | null): Record<string, any> | null {
  if (['slicerDate', 'slicerDateRange', 'slicerPeriod', 'slicerSlider', 'slicerSearch', 'slicerToggle', 'slicerReset'].includes(filter.visual)) return null;
  const own = slicerFields(filter);
  // A list asks its subtitle and icon fields too, ordered by its title.
  const fields = filter.visual === 'slicerList' && own.length
    ? [...new Set([own[0], ...(filter.wells.details ?? []), ...(filter.wells.icon ?? [])])]
    : own;
  if (!fields.length) return null;
  // A list filter may show a measure beside each value; bars are sorted by it.
  const amount = LIST_AMOUNT.has(filter.visual) ? filter.wells.values?.[0] : undefined;
  const order = filter.visual === 'slicerBars' && amount
    ? { [amount]: 'desc' }
    : Object.fromEntries((filter.visual === 'slicerList' ? own.slice(0, 1) : fields).map((f) => [f, 'asc']));
  return applyFilters({ dimensions: fields, ...(amount ? { measures: [amount] } : {}), order, limit: OPTION_LIMIT }, active, meta, filter.id);
}

const LIST_AMOUNT = new Set(['slicerButtons', 'slicerBars', 'slicerList']);

export type ListItem = { value: string; title: string; subtitle: string; icon: AssetIcon; amount: number | null };

/** A list filter's items: one per title, its subtitle the other fields joined with " · ", the
 * icon read from the icon field, the amount (if any). */
export function listItems(rows: Row[], chart: ChartSpec, label: (field: string, v: unknown) => string): ListItem[] {
  const title = chart.wells.field?.[0];
  if (!title) return [];
  const details = chart.wells.details ?? [];
  const icon = chart.wells.icon?.[0];
  const amount = chart.wells.values?.[0];
  const seen = new Set<string>();
  const out: ListItem[] = [];
  rows.forEach((r) => {
    const v = r[title];
    if (v === null || v === undefined || v === '') return;
    const value = String(v);
    if (seen.has(value)) return;
    seen.add(value);
    const n = amount ? Number(r[amount]) : NaN;
    out.push({
      value,
      title: label(title, v),
      subtitle: details.map((d) => (r[d] === null || r[d] === undefined || r[d] === '' ? '' : label(d, r[d]))).filter(Boolean).join(' · '),
      icon: assetIconKind(icon ? String(r[icon] ?? '') : ''),
      amount: amount && r[amount] !== null && Number.isFinite(n) ? n : null,
    });
  });
  return out;
}

export type BarRow = { value: string; label: string; amount: number; share: number };

/** A bar filter's rows: each value with its amount, as a share of the largest (0 to 1). */
export function barRows(rows: Row[], field: string, measure: string, label: (v: unknown) => string): BarRow[] {
  const kept = rows
    .filter((r) => r[field] !== null && r[field] !== undefined && r[field] !== '')
    .map((r) => {
      const n = Number(r[measure]);
      return { value: String(r[field]), label: label(r[field]), amount: Number.isFinite(n) && r[measure] !== null ? n : 0 };
    });
  const max = Math.max(0, ...kept.map((r) => r.amount));
  return kept.map((r) => ({ ...r, share: max > 0 ? r.amount / max : 0 }));
}

/** A `YYYY-MM-DD` date moved by `days`, in UTC (no time zone shifts). */
export function stepDay(iso: string, days: number): string {
  const [y, m, d] = iso.split('-').map(Number);
  const t = new Date(Date.UTC(y, m - 1, d + days));
  return t.toISOString().slice(0, 10);
}

/** A number range's lowest and highest value, narrowed by the other filters. */
export function boundsQueries(filter: ChartSpec, active: ActiveFilter[], meta: JoinInfo[] | null): [Record<string, any>, Record<string, any>] | null {
  const field = slicerFields(filter)[0];
  if (filter.visual !== 'slicerSlider' || !field) return null;
  const q = (dir: 'asc' | 'desc') => applyFilters(
    { dimensions: [field], order: { [field]: dir }, limit: 1, filters: [{ member: field, operator: 'set' }] }, active, meta, filter.id,
  );
  return [q('asc'), q('desc')];
}

// ---- The tree ----

export type TreeNode = { name: string; path: string[]; children: TreeNode[] };

const blank = (v: unknown) => v === null || v === undefined || v === '';

/** The rows nested by level; a row stops at its first empty level. */
export function buildTree(rows: Row[], levels: string[]): TreeNode[] {
  const top: TreeNode[] = [];
  rows.forEach((r) => {
    let list = top;
    const path: string[] = [];
    for (const level of levels) {
      const v = r[level];
      if (blank(v)) break;
      const name = String(v);
      path.push(name);
      let node = list.find((n) => n.name === name);
      if (!node) {
        node = { name, path: [...path], children: [] };
        list.push(node);
      }
      list = node.children;
    }
  });
  return top;
}

const startsWith = (path: string[], prefix: string[]) => prefix.length <= path.length && prefix.every((v, i) => path[i] === v);
const same = (a: string[], b: string[]) => a.length === b.length && startsWith(a, b);

/** A node's checkbox: checked (itself or an ancestor), partly (a descendant) or not. */
export function nodeState(paths: string[][], node: TreeNode): 'on' | 'some' | 'off' {
  if (paths.some((p) => startsWith(node.path, p))) return 'on';
  if (paths.some((p) => startsWith(p, node.path))) return 'some';
  return 'off';
}

function find(tree: TreeNode[], path: string[]): TreeNode | undefined {
  let list = tree;
  let node: TreeNode | undefined;
  for (const v of path) {
    node = list.find((n) => n.name === v);
    if (!node) return undefined;
    list = node.children;
  }
  return node;
}

/** Checks or unchecks a node: a parent stands for all its children; unchecking one child of a
 * checked parent keeps its siblings; checking the last child folds them into the parent. */
export function toggleNode(paths: string[][], node: TreeNode, tree: TreeNode[]): string[][] {
  const state = nodeState(paths, node);
  if (state !== 'on') {
    let next = [...paths.filter((p) => !startsWith(p, node.path)), node.path];
    // Fold upwards while every sibling is checked.
    for (let depth = node.path.length - 1; depth >= 1; depth -= 1) {
      const parent = find(tree, node.path.slice(0, depth));
      if (!parent || !parent.children.every((c) => next.some((p) => same(p, c.path)))) break;
      next = [...next.filter((p) => !startsWith(p, parent.path)), parent.path];
    }
    return next;
  }
  // Unchecking: the checked ancestor (or itself) splits into its other branches.
  const owner = paths.find((p) => startsWith(node.path, p))!;
  let next = paths.filter((p) => p !== owner);
  for (let depth = owner.length; depth < node.path.length; depth += 1) {
    const parent = find(tree, node.path.slice(0, depth));
    parent?.children.filter((c) => c.name !== node.path[depth]).forEach((c) => next.push(c.path));
  }
  next = next.filter((p) => !startsWith(p, node.path));
  return next;
}
