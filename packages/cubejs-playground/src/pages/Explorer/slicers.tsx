// The dashboard filters on the canvas: dropdown, buttons, tree, tree dropdown, date, date range,
// period, number range and search. Each keeps its selection in the dashboard's FilterProvider.

import {
  ReactNode, useEffect, useMemo, useState,
} from 'react';
import {
  Check, ChevronDown, ChevronLeft, ChevronRight, Minus, RotateCcw, Search, X,
} from 'lucide-react';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { formatValue, Row } from '../Schema/preview';
import { lookup } from './ChartView';
import { useLoader } from './sourceLoad';
import {
  ChartSpec, DATE_RANGES, DateRange, defaultSlicer, Selection,
} from './dashboards';
import {
  barRows, boundsQueries, buildTree, listItems, nodeState, optionsQuery, slicerFields, stepDay, toggleNode, TreeNode,
} from './filters';
import { normalizeName } from './maps';
import { AssetIconView } from './assetIcons';
import { useDashboardFilters } from './filterContext';
import type { CubeMeta } from './meta';
import { VISUAL_BY_ID } from './visuals';

type Props = { chart: ChartSpec; basePath: string; workspaceId: string; cubes: CubeMeta[] | null };

const isEmpty = (s: Selection | undefined) => !s || !(
  s.values?.length || s.paths?.length || s.from || s.to || s.text?.trim() || (s.preset && s.preset !== 'All time')
);

/** A query's rows with the other filters applied, again whenever it or they change. */
function useRows(basePath: string, workspaceId: string, query: Record<string, any> | null, except: string) {
  const { filtered } = useDashboardFilters();
  const loader = useLoader(basePath, workspaceId);
  const key = JSON.stringify(query);
  const [state, setState] = useState<{ rows: Row[] | null; error: string | null }>({ rows: null, error: null });
  useEffect(() => {
    if (!query) {
      setState({ rows: null, error: null });
      return undefined;
    }
    let live = true;
    filtered(query, except, except).then(loader).then(
      (rows) => live && setState({ rows, error: null }),
      (e) => live && setState({ rows: null, error: e?.message || 'The query failed' }),
    );
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loader, key, filtered]);
  return state;
}

const Box = ({ state }: { state: 'on' | 'some' | 'off' }) => (
  <span
    aria-hidden
    className={cn(
      'tw:flex tw:size-3.5 tw:flex-none tw:items-center tw:justify-center tw:rounded-[3px] tw:border',
      state === 'off' ? 'tw:border-input' : 'tw:border-primary tw:bg-primary tw:text-primary-foreground',
    )}
  >
    {state === 'on' ? <Check className="tw:size-3" strokeWidth={3} /> : null}
    {state === 'some' ? <Minus className="tw:size-3" strokeWidth={3} /> : null}
  </span>
);

const inputClass = 'tw:h-8 tw:w-full tw:min-w-0 tw:rounded-md tw:border tw:border-input tw:bg-background tw:px-2 tw:text-xs tw:text-foreground tw:outline-none tw:focus-visible:border-ring tw:focus-visible:ring-2 tw:focus-visible:ring-ring/40';

/** A list of options with checkboxes (or a single choice), an "All" row and a search box. */
function OptionList({
  options, chosen, multi, selectAll, onChange, search = true,
}: {
  options: { value: string; label: string }[]; chosen: string[]; multi: boolean; selectAll: boolean;
  onChange: (values: string[]) => void; search?: boolean;
}) {
  const [q, setQ] = useState('');
  const shown = q ? options.filter((o) => o.label.toLowerCase().includes(q.toLowerCase())) : options;
  const pick = (v: string) => {
    if (!multi) onChange(chosen.length === 1 && chosen[0] === v ? [] : [v]);
    else onChange(chosen.includes(v) ? chosen.filter((x) => x !== v) : [...chosen, v]);
  };
  return (
    <div className="tw:flex tw:min-h-0 tw:flex-col tw:gap-1">
      {search && options.length > 8 ? (
        <div className="tw:relative">
          <Search className="tw:pointer-events-none tw:absolute tw:left-2 tw:top-2 tw:size-3.5 tw:text-muted-foreground" />
          <input aria-label="Search the values" value={q} onChange={(e) => setQ(e.target.value)} placeholder="Search" className={cn(inputClass, 'tw:pl-7')} />
        </div>
      ) : null}
      <div className="tw:min-h-0 tw:flex-1 tw:overflow-y-auto" role="listbox" aria-multiselectable={multi}>
        {selectAll ? (
          <button type="button" role="option" aria-selected={!chosen.length} onClick={() => onChange([])} className="tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:border-0 tw:bg-transparent tw:px-1.5 tw:py-1 tw:text-left tw:text-xs tw:text-foreground tw:hover:bg-accent">
            <Box state={chosen.length ? 'off' : 'on'} />
            <span className="tw:font-medium">All</span>
          </button>
        ) : null}
        {shown.map((o) => (
          <button key={o.value} type="button" role="option" aria-selected={chosen.includes(o.value)} onClick={() => pick(o.value)} className="tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:border-0 tw:bg-transparent tw:px-1.5 tw:py-1 tw:text-left tw:text-xs tw:text-foreground tw:hover:bg-accent" data-testid="slicer-option">
            <Box state={chosen.includes(o.value) ? 'on' : 'off'} />
            <span className="tw:truncate" title={o.label}>{o.label}</span>
          </button>
        ))}
        {!shown.length ? <div className="tw:px-1.5 tw:py-1 tw:text-xs tw:text-muted-foreground">No values</div> : null}
      </div>
    </div>
  );
}

/** The tree with checkboxes; with `depth`, only the nodes of that level can be checked. */
function Tree({
  tree, paths, onChange, depth, open: startOpen,
}: { tree: TreeNode[]; paths: string[][]; onChange: (paths: string[][]) => void; depth?: number; open?: number }) {
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const [closed, setClosed] = useState<Set<string>>(() => new Set());
  const key = (n: TreeNode) => JSON.stringify(n.path);
  const isOpen = (n: TreeNode) => (startOpen !== undefined && n.path.length < startOpen ? !closed.has(key(n)) : open.has(key(n)));
  const flip = (n: TreeNode) => {
    const k = key(n);
    if (startOpen !== undefined && n.path.length < startOpen) setClosed((s) => { const x = new Set(s); if (x.has(k)) x.delete(k); else x.add(k); return x; });
    else setOpen((s) => { const x = new Set(s); if (x.has(k)) x.delete(k); else x.add(k); return x; });
  };
  const rows: ReactNode[] = [];
  const walk = (nodes: TreeNode[]) => nodes.forEach((n) => {
    const leaf = !n.children.length || (depth !== undefined && n.path.length >= depth);
    const checkable = depth === undefined || n.path.length === depth;
    const state = nodeState(paths, n);
    rows.push(
      <div key={key(n)} role="treeitem" aria-level={n.path.length} aria-expanded={leaf ? undefined : isOpen(n)} aria-selected={state === 'on'} className="tw:flex tw:items-center tw:gap-1 tw:rounded tw:py-0.5 tw:pr-1 tw:text-xs tw:hover:bg-accent" style={{ paddingLeft: (n.path.length - 1) * 14 }} data-testid="slicer-node">
        {leaf ? <span className="tw:size-4 tw:flex-none" /> : (
          <button type="button" aria-label={isOpen(n) ? `Collapse ${n.name}` : `Expand ${n.name}`} onClick={() => flip(n)} className="tw:flex tw:size-4 tw:flex-none tw:cursor-pointer tw:items-center tw:justify-center tw:rounded tw:border-0 tw:bg-transparent tw:p-0 tw:text-muted-foreground tw:hover:text-foreground">
            {isOpen(n) ? <ChevronDown className="tw:size-3.5" /> : <ChevronRight className="tw:size-3.5" />}
          </button>
        )}
        {checkable ? (
          <button type="button" onClick={() => onChange(toggleNode(paths, n, tree))} className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-2 tw:border-0 tw:bg-transparent tw:p-0 tw:text-left tw:text-xs tw:text-foreground">
            <Box state={state} />
            <span className="tw:truncate" title={n.name}>{n.name}</span>
          </button>
        ) : (
          <button type="button" onClick={() => flip(n)} className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-2 tw:border-0 tw:bg-transparent tw:p-0 tw:text-left tw:text-xs tw:font-medium tw:text-muted-foreground">
            {state !== 'off' ? <Box state="some" /> : null}
            <span className="tw:truncate" title={n.name}>{n.name}</span>
          </button>
        )}
      </div>,
    );
    if (!leaf && isOpen(n)) walk(n.children);
  });
  walk(tree);
  return <div role="tree" className="tw:min-h-0 tw:flex-1 tw:overflow-y-auto">{rows.length ? rows : <div className="tw:px-1.5 tw:py-1 tw:text-xs tw:text-muted-foreground">No values</div>}</div>;
}

const summary = (labels: string[], none = 'All') => {
  if (!labels.length) return none;
  if (labels.length === 1) return labels[0];
  return `${labels[0]} +${labels.length - 1}`;
};

function Trigger({ label, active, testId }: { label: string; active: boolean; testId: string }) {
  return (
    <PopoverTrigger asChild>
      <button type="button" className={cn(inputClass, 'tw:flex tw:cursor-pointer tw:items-center tw:gap-1 tw:text-left', active && 'tw:border-primary/60')} data-testid={testId}>
        <span className="tw:min-w-0 tw:flex-1 tw:truncate">{label}</span>
        <ChevronDown className="tw:size-3.5 tw:flex-none tw:text-muted-foreground" />
      </button>
    </PopoverTrigger>
  );
}

/** A filter on the canvas, with its title and a clear button. */
export function SlicerView({
  chart, basePath, workspaceId, cubes,
}: Props) {
  const { selections, select } = useDashboardFilters();
  const look = useMemo(() => lookup(cubes), [cubes]);
  const sel = selections[chart.id];
  const set = (s: Selection | null) => select(chart.id, s);
  const fields = slicerFields(chart);
  const field = fields[0];
  const slicer = chart.slicer ?? defaultSlicer(chart.visual);
  // The other filters are applied by useRows.
  const opts = useMemo(() => (cubes ? optionsQuery(chart, [], cubes) : null), [chart, cubes]);
  const bounds = useMemo(() => (cubes ? boundsQueries(chart, [], cubes) : null), [chart, cubes]);
  const options = useRows(basePath, workspaceId, opts, chart.id);
  const lo = useRows(basePath, workspaceId, bounds?.[0] ?? null, chart.id);
  const hi = useRows(basePath, workspaceId, bounds?.[1] ?? null, chart.id);
  const label = (f: string, v: unknown) => formatValue(v, look.type(f)) ?? String(v);

  if (chart.visual === 'slicerReset') return <ResetButton chart={chart} />;
  if (!field) {
    return (
      <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:px-2 tw:text-center tw:text-xs tw:text-muted-foreground" data-testid="chart-hint">
        Drag a field from the Data pane to {VISUAL_BY_ID[chart.visual].wells[0].label}.
      </div>
    );
  }
  const loading = (opts && !options.rows && !options.error) ? <div className="tw:flex tw:flex-1 tw:items-center tw:justify-center"><Spinner /></div> : null;
  const error = options.error ?? lo.error ?? hi.error;

  const values = (options.rows ?? [])
    .map((r) => r[field])
    .filter((v) => v !== null && v !== undefined && v !== '')
    .map((v) => ({ value: String(v), label: label(field, v) }));
  const chosen = sel?.values ?? [];
  // The measure shown beside each value (buttons: optional; bars: required).
  const amountField = chart.wells.values?.[0];
  const bars = amountField ? barRows(options.rows ?? [], field, amountField, (v) => label(field, v)) : [];
  const amountOf = new Map(bars.map((b) => [b.value, b.amount]));
  const amountText = (n: number | undefined) => (amountField && n !== undefined ? label(amountField, n) : null);
  const total = bars.reduce((a, b) => a + b.amount, 0);
  const pickValue = (v: string) => {
    if (!slicer.multi) set({ values: chosen.length === 1 && chosen[0] === v ? [] : [v] });
    else set({ values: chosen.includes(v) ? chosen.filter((x) => x !== v) : [...chosen, v] });
  };
  const tree = buildTree(options.rows ?? [], fields);
  const paths = sel?.paths ?? [];

  let body: ReactNode = null;
  switch (chart.visual) {
    case 'slicerDropdown':
      body = (
        <Popover>
          <Trigger label={summary(chosen.map((v) => values.find((o) => o.value === v)?.label ?? v))} active={chosen.length > 0} testId="slicer-trigger" />
          <PopoverContent align="start" className="tw:flex tw:max-h-80 tw:w-64 tw:flex-col tw:p-2">
            {loading ?? <OptionList options={values} chosen={chosen} multi={slicer.multi} selectAll={slicer.selectAll} onChange={(v) => set({ values: v })} />}
          </PopoverContent>
        </Popover>
      );
      break;
    case 'slicerButtons': {
      const vertical = slicer.orientation === 'vertical';
      if (slicer.style === 'segmented') {
        // One joined bar: the value on top, its amount below (like "Santos · 29").
        const segment = (key: string, text: string, amount: string | null, on: boolean, onClick: () => void) => (
          <button
            key={key}
            type="button"
            aria-pressed={on}
            onClick={onClick}
            title={amount ? `${text} · ${amount}` : text}
            data-testid="slicer-segment"
            className={cn(
              'tw:flex tw:min-w-0 tw:cursor-pointer tw:flex-col tw:items-center tw:justify-center tw:rounded-md tw:border-0 tw:px-2 tw:py-1 tw:text-xs tw:transition-colors',
              vertical ? 'tw:w-full' : 'tw:flex-1',
              on ? 'tw:bg-background tw:font-semibold tw:text-foreground tw:shadow-sm' : 'tw:bg-transparent tw:text-muted-foreground tw:hover:text-foreground',
            )}
          >
            <span className="tw:max-w-full tw:truncate">{text}</span>
            {amount !== null ? <span className="tw:text-[11px] tw:font-normal tw:tabular-nums tw:text-muted-foreground" data-testid="slicer-amount">{amount}</span> : null}
          </button>
        );
        body = loading ?? (
          <div className={cn('tw:flex tw:gap-1 tw:rounded-lg tw:bg-muted tw:p-1', vertical ? 'tw:flex-col' : 'tw:flex-row')} role="group" aria-label={chart.title}>
            {slicer.selectAll ? segment('*all', 'All', amountField ? amountText(total) : null, !chosen.length, () => set({ values: [] })) : null}
            {values.map((o) => segment(o.value, o.label, amountText(amountOf.get(o.value)), chosen.includes(o.value), () => pickValue(o.value)))}
          </div>
        );
        break;
      }
      const pick = (v: string) => {
        if (!slicer.multi) set({ values: chosen.length === 1 && chosen[0] === v ? [] : [v] });
        else set({ values: chosen.includes(v) ? chosen.filter((x) => x !== v) : [...chosen, v] });
      };
      const button = (key: string, text: string, on: boolean, onClick: () => void, amount: string | null = null) => (
        <button
          key={key}
          type="button"
          aria-pressed={on}
          onClick={onClick}
          title={text}
          data-testid="slicer-button"
          className={cn(
            'tw:cursor-pointer tw:truncate tw:rounded-md tw:border tw:px-2.5 tw:py-0.5 tw:text-xs tw:font-medium tw:transition-colors',
            vertical ? 'tw:w-full tw:text-left' : 'tw:max-w-[14rem] tw:flex-none',
            on ? 'tw:border-primary tw:bg-primary tw:text-primary-foreground' : 'tw:border-border tw:bg-background tw:text-foreground tw:hover:bg-accent',
          )}
        >
          {text}
          {amount !== null ? <span className={cn('tw:ml-1.5 tw:tabular-nums', on ? 'tw:opacity-80' : 'tw:text-muted-foreground')} data-testid="slicer-amount">{amount}</span> : null}
        </button>
      );
      body = loading ?? (
        <div className={cn('tw:flex tw:min-h-0 tw:flex-1 tw:gap-1 tw:overflow-auto', vertical ? 'tw:flex-col' : 'tw:flex-wrap tw:content-start')} role="group" aria-label={chart.title}>
          {slicer.selectAll ? button('*all', 'All', !chosen.length, () => set({ values: [] }), amountField ? amountText(total) : null) : null}
          {values.map((o) => button(o.value, o.label, chosen.includes(o.value), () => pick(o.value), amountText(amountOf.get(o.value))))}
        </div>
      );
      break;
    }
    case 'slicerTree':
      body = loading ?? <Tree tree={tree} paths={paths} onChange={(p) => set({ paths: p })} open={1} />;
      break;
    case 'slicerTreeDropdown':
      body = <TreeDropdown tree={tree} paths={paths} levels={fields.map((f) => look.title(f))} onChange={(p) => set({ paths: p })} loading={loading} />;
      break;
    case 'slicerDate': {
      const input = (
        <input type="date" aria-label={look.title(field)} value={sel?.from ?? ''} onChange={(e) => set(e.target.value ? { from: e.target.value } : null)} className={inputClass} data-testid="slicer-date" />
      );
      if (!slicer.stepper) {
        body = input;
        break;
      }
      // Previous / next day and today, like a day planner.
      const now = new Date();
      const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, '0')}-${String(now.getDate()).padStart(2, '0')}`;
      const step = (days: number) => set({ from: stepDay(sel?.from || today, days) });
      const arrow = 'tw:flex tw:size-8 tw:flex-none tw:cursor-pointer tw:items-center tw:justify-center tw:rounded-md tw:border tw:border-input tw:bg-background tw:text-foreground tw:hover:bg-accent';
      body = (
        <div className="tw:flex tw:items-center tw:gap-1.5" data-testid="slicer-stepper">
          <button type="button" aria-label="Previous day" title="Previous day" onClick={() => step(-1)} className={arrow} data-testid="slicer-prev"><ChevronLeft className="tw:size-4" /></button>
          {input}
          <button type="button" aria-label="Next day" title="Next day" onClick={() => step(1)} className={arrow} data-testid="slicer-next"><ChevronRight className="tw:size-4" /></button>
          <button type="button" onClick={() => set({ from: today })} className="tw:h-8 tw:flex-none tw:cursor-pointer tw:rounded-md tw:border tw:border-input tw:bg-background tw:px-3 tw:text-xs tw:font-medium tw:text-foreground tw:hover:bg-accent" data-testid="slicer-today">Today</button>
        </div>
      );
      break;
    }
    case 'slicerBars':
      // Each value with a bar as long as its share of the largest; a click filters by it.
      body = loading ?? (
        <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col tw:gap-0.5 tw:overflow-y-auto" role="group" aria-label={chart.title}>
          {bars.map((b) => {
            const on = chosen.includes(b.value);
            const dim = chosen.length > 0 && !on;
            return (
              <button
                key={b.value}
                type="button"
                aria-pressed={on}
                onClick={() => pickValue(b.value)}
                title={`${b.label} · ${amountText(b.amount)}`}
                data-testid="slicer-bar"
                className={cn('tw:flex tw:w-full tw:cursor-pointer tw:flex-col tw:gap-0.5 tw:rounded tw:border-0 tw:bg-transparent tw:px-1.5 tw:py-1 tw:text-left tw:hover:bg-accent', dim && 'tw:opacity-50')}
              >
                <span className="tw:flex tw:w-full tw:items-baseline tw:gap-2 tw:text-xs">
                  <span className={cn('tw:min-w-0 tw:flex-1 tw:truncate tw:text-foreground', on && 'tw:font-semibold')}>{b.label}</span>
                  <span className="tw:flex-none tw:tabular-nums tw:text-muted-foreground" data-testid="slicer-amount">{amountText(b.amount)}</span>
                </span>
                <span className="tw:block tw:h-1.5 tw:w-full tw:overflow-hidden tw:rounded-full tw:bg-muted">
                  <span data-testid="slicer-bar-fill" className={cn('tw:block tw:h-full tw:rounded-full', on ? 'tw:bg-primary' : 'tw:bg-primary/45')} style={{ width: `${Math.max(b.share * 100, b.amount > 0 ? 2 : 0)}%` }} />
                </span>
              </button>
            );
          })}
          {!bars.length ? <div className="tw:px-1.5 tw:py-1 tw:text-xs tw:text-muted-foreground">No values</div> : null}
        </div>
      );
      break;
    case 'slicerDateRange':
      body = (
        <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-1.5 tw:[&>input]:min-w-[8.5rem] tw:[&>input]:flex-1">
          <input type="date" aria-label="From" value={sel?.from ?? ''} max={sel?.to ?? undefined} onChange={(e) => set({ ...sel, from: e.target.value || null })} className={inputClass} data-testid="slicer-from" />
          <input type="date" aria-label="To" value={sel?.to ?? ''} min={sel?.from ?? undefined} onChange={(e) => set({ ...sel, to: e.target.value || null })} className={inputClass} data-testid="slicer-to" />
        </div>
      );
      break;
    case 'slicerPeriod': {
      const now: DateRange = sel?.preset ?? 'All time';
      body = (
        // Chips when there is room, a select in a narrow card.
        <div className="tw:@container">
        <select aria-label={chart.title || 'Period'} value={now} onChange={(e) => set(e.target.value === 'All time' ? null : { preset: e.target.value as DateRange })} className={cn(inputClass, 'tw:@xs:hidden')} data-testid="slicer-period-select">
          {DATE_RANGES.map((r) => <option key={r} value={r}>{r}</option>)}
        </select>
        <div className="tw:hidden tw:flex-wrap tw:gap-1.5 tw:@xs:flex" role="radiogroup" aria-label={chart.title}>
          {DATE_RANGES.map((r) => (
            <button key={r} type="button" role="radio" aria-checked={now === r} onClick={() => set(r === 'All time' ? null : { preset: r })} data-testid="slicer-period" className={cn('tw:cursor-pointer tw:rounded-full tw:border tw:px-3 tw:py-1 tw:text-xs tw:font-medium', now === r ? 'tw:border-primary tw:bg-primary tw:text-primary-foreground' : 'tw:border-border tw:bg-background tw:hover:bg-accent')}>
              {r}
            </button>
          ))}
        </div>
        </div>
      );
      break;
    }
    case 'slicerSlider': {
      const min = Number(lo.rows?.[0]?.[field]);
      const max = Number(hi.rows?.[0]?.[field]);
      body = Number.isFinite(min) && Number.isFinite(max) && lo.rows && hi.rows
        ? <RangeSlider min={min} max={max} from={sel?.from} to={sel?.to} format={(n) => label(field, n)} onChange={(f, t) => set(f === null && t === null ? null : { from: f, to: t })} />
        : (lo.error || hi.error ? null : <div className="tw:flex tw:flex-1 tw:items-center tw:justify-center"><Spinner /></div>);
      break;
    }
    case 'slicerToggle': {
      const value = slicer.toggleValue || 'true';
      const on = chosen.length === 1 && chosen[0] === value;
      body = (
        <button
          type="button"
          aria-pressed={on}
          onClick={() => set(on ? null : { values: [value] })}
          data-testid="slicer-toggle"
          className={cn(
            'tw:flex tw:h-9 tw:w-full tw:cursor-pointer tw:items-center tw:justify-center tw:gap-2 tw:rounded-lg tw:border tw:px-3 tw:text-sm tw:font-medium tw:transition-colors',
            on ? 'tw:border-primary tw:bg-primary/10 tw:text-primary' : 'tw:border-border tw:bg-background tw:text-foreground tw:hover:bg-accent',
          )}
        >
          {on ? <Check className="tw:size-4" /> : null}
          <span className="tw:truncate">{chart.title || `${look.title(field)}: ${value}`}</span>
        </button>
      );
      break;
    }
    case 'slicerList':
      body = loading ?? (
        <ItemList
          title={chart.title}
          items={listItems(options.rows ?? [], chart, label)}
          chosen={chosen}
          amount={(n) => amountText(n ?? undefined)}
          onPick={(v) => pickValue(v)}
        />
      );
      break;
    case 'slicerSearch':
      body = <SearchBox text={sel?.text ?? ''} onChange={(t) => set(t ? { text: t } : null)} placeholder={`Search ${look.title(field)}`} />;
      break;
    default:
  }

  if (chart.visual === 'slicerList' || chart.visual === 'slicerToggle') {
    return (
      <div className="tw:relative tw:flex tw:h-full tw:min-h-0 tw:flex-col" data-testid="slicer" data-slicer={chart.visual}>
        {error ? <div role="alert" className="tw:text-xs tw:text-destructive">{error}</div> : body}
      </div>
    );
  }
  return (
    <div className="tw:relative tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-1.5" data-testid="slicer" data-slicer={chart.visual}>
      <div className="tw:flex tw:min-h-5 tw:items-center tw:gap-1 tw:text-[11px] tw:font-medium tw:uppercase tw:tracking-wide tw:text-muted-foreground">
        {/* The fields, unless the card's title already names the filter. */}
        <span className="tw:min-w-0 tw:flex-1 tw:truncate">{chart.format.showTitle ? '' : fields.map((f) => look.title(f)).join(' › ')}</span>
        {!isEmpty(sel) ? (
          <button type="button" aria-label="Clear the filter" title="Clear the filter" onClick={() => set(null)} className="tw:flex tw:size-5 tw:flex-none tw:cursor-pointer tw:items-center tw:justify-center tw:rounded tw:border-0 tw:bg-transparent tw:p-0 tw:normal-case tw:text-muted-foreground tw:hover:bg-accent tw:hover:text-foreground" data-testid="slicer-clear">
            <X className="tw:size-3.5" />
          </button>
        ) : null}
      </div>
      {error ? <div role="alert" className="tw:text-xs tw:text-destructive">{error}</div> : body}
    </div>
  );
}

function TreeDropdown({
  tree, paths, levels, onChange, loading,
}: { tree: TreeNode[]; paths: string[][]; levels: string[]; onChange: (p: string[][]) => void; loading: ReactNode }) {
  // The level whose nodes are picked; the ones above group them.
  const [depth, setDepth] = useState(levels.length);
  const level = Math.min(depth, levels.length);
  const names = paths.map((p) => p[p.length - 1]);
  return (
    <Popover>
      <Trigger label={summary(names)} active={paths.length > 0} testId="slicer-trigger" />
      <PopoverContent align="start" className="tw:flex tw:max-h-96 tw:w-72 tw:flex-col tw:gap-2 tw:p-2">
        {levels.length > 1 ? (
          <label className="tw:flex tw:items-center tw:gap-2 tw:text-xs">
            <span className="tw:text-muted-foreground">Level</span>
            <select
              aria-label="Level"
              value={level}
              onChange={(e) => {
                const d = Number(e.target.value);
                setDepth(d);
                // A choice at another level would not show: start over.
                if (paths.some((p) => p.length !== d)) onChange([]);
              }}
              className={cn(inputClass, 'tw:h-7')}
              data-testid="slicer-level"
            >
              {levels.map((l, i) => <option key={l} value={i + 1}>{l}</option>)}
            </select>
          </label>
        ) : null}
        {loading ?? <Tree tree={tree} paths={paths} onChange={onChange} depth={level} open={level} />}
      </PopoverContent>
    </Popover>
  );
}

function SearchBox({ text, onChange, placeholder }: { text: string; onChange: (t: string) => void; placeholder: string }) {
  const [value, setValue] = useState(text);
  useEffect(() => setValue(text), [text]);
  // Asks once the typing stops.
  useEffect(() => {
    if (value === text) return undefined;
    const t = setTimeout(() => onChange(value.trim()), 350);
    return () => clearTimeout(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value]);
  return (
    <div className="tw:relative">
      <Search className="tw:pointer-events-none tw:absolute tw:left-2 tw:top-2 tw:size-3.5 tw:text-muted-foreground" />
      <input aria-label={placeholder} value={value} onChange={(e) => setValue(e.target.value)} placeholder={placeholder} className={cn(inputClass, 'tw:pl-7')} data-testid="slicer-search" />
    </div>
  );
}

/** Two thumbs on one track, between the data's lowest and highest value. */
function RangeSlider({
  min, max, from, to, format, onChange,
}: { min: number; max: number; from?: string | null; to?: string | null; format: (n: number) => string; onChange: (from: string | null, to: string | null) => void }) {
  const span = max - min;
  const step = span > 0 && Number.isInteger(min) && Number.isInteger(max) && span >= 20 ? 1 : (span || 1) / 100;
  const a = from != null && from !== '' ? Math.max(min, Number(from)) : min;
  const b = to != null && to !== '' ? Math.min(max, Number(to)) : max;
  const [lo, setLo] = useState(a);
  const [hi, setHi] = useState(b);
  useEffect(() => { setLo(a); setHi(b); }, [a, b]);
  // Sends on release: a drag asks once.
  const commit = (l: number, h: number) => onChange(l <= min ? null : String(round(l)), h >= max ? null : String(round(h)));
  const round = (n: number) => Number(n.toFixed(6));
  const pct = (n: number) => (span > 0 ? ((n - min) / span) * 100 : 0);
  const thumb = 'tw:pointer-events-none tw:absolute tw:inset-0 tw:h-5 tw:w-full tw:appearance-none tw:bg-transparent tw:[&::-webkit-slider-thumb]:pointer-events-auto tw:[&::-webkit-slider-thumb]:size-4 tw:[&::-webkit-slider-thumb]:appearance-none tw:[&::-webkit-slider-thumb]:rounded-full tw:[&::-webkit-slider-thumb]:border-2 tw:[&::-webkit-slider-thumb]:border-primary tw:[&::-webkit-slider-thumb]:bg-background tw:[&::-webkit-slider-thumb]:cursor-pointer tw:[&::-moz-range-thumb]:pointer-events-auto tw:[&::-moz-range-thumb]:size-3.5 tw:[&::-moz-range-thumb]:rounded-full tw:[&::-moz-range-thumb]:border-2 tw:[&::-moz-range-thumb]:border-primary tw:[&::-moz-range-thumb]:bg-background';
  return (
    <div className="tw:flex tw:flex-col tw:gap-1 tw:px-1" data-testid="slicer-slider">
      <div className="tw:relative tw:h-5">
        <div className="tw:absolute tw:inset-x-0 tw:top-2 tw:h-1 tw:rounded-full tw:bg-muted" />
        <div className="tw:absolute tw:top-2 tw:h-1 tw:rounded-full tw:bg-primary" style={{ left: `${pct(lo)}%`, right: `${100 - pct(hi)}%` }} />
        <input type="range" aria-label="Minimum" min={min} max={max} step={step} value={lo} onChange={(e) => setLo(Math.min(Number(e.target.value), hi))} onPointerUp={() => commit(lo, hi)} onKeyUp={() => commit(lo, hi)} className={thumb} />
        <input type="range" aria-label="Maximum" min={min} max={max} step={step} value={hi} onChange={(e) => setHi(Math.max(Number(e.target.value), lo))} onPointerUp={() => commit(lo, hi)} onKeyUp={() => commit(lo, hi)} className={thumb} />
      </div>
      <div className="tw:flex tw:justify-between tw:text-[11px] tw:tabular-nums tw:text-muted-foreground">
        <span>{format(lo)}</span>
        <span>{format(hi)}</span>
      </div>
    </div>
  );
}

/** "Clear filters": empties every filter of the dashboard (their defaults too). */
function ResetButton({ chart }: { chart: ChartSpec }) {
  const { selections, select } = useDashboardFilters();
  const any = Object.values(selections).some((x) => !isEmpty(x));
  return (
    <div className="tw:flex tw:h-full tw:items-center" data-testid="slicer" data-slicer="slicerReset">
      <button
        type="button"
        disabled={!any}
        onClick={() => Object.keys(selections).forEach((id) => select(id, null))}
        data-testid="slicer-reset"
        className="tw:flex tw:cursor-pointer tw:items-center tw:gap-1.5 tw:rounded-md tw:border-0 tw:bg-transparent tw:px-2 tw:py-1 tw:text-sm tw:font-medium tw:text-muted-foreground tw:hover:text-foreground tw:disabled:cursor-default tw:disabled:opacity-50"
      >
        <RotateCcw className="tw:size-4" />
        {chart.title || 'Clear filters'}
      </button>
    </div>
  );
}

/** The list filter: a search box, the count, and each item with its icon, title and subtitle. */
function ItemList({
  title, items, chosen, amount, onPick,
}: {
  title: string; items: ReturnType<typeof listItems>; chosen: string[]; amount: (n: number | null) => string | null; onPick: (v: string) => void;
}) {
  const [text, setText] = useState('');
  const needle = normalizeName(text);
  const shown = needle ? items.filter((i) => normalizeName(`${i.title} ${i.subtitle}`).includes(needle)) : items;
  return (
    <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col tw:gap-2">
      <label className="tw:flex tw:h-10 tw:flex-none tw:items-center tw:gap-2 tw:rounded-lg tw:bg-muted tw:px-3 tw:text-muted-foreground">
        <Search className="tw:size-4 tw:flex-none" />
        <input
          type="search"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder="Search"
          aria-label="Search the list"
          data-testid="slicer-list-search"
          className="tw:h-full tw:min-w-0 tw:flex-1 tw:border-0 tw:bg-transparent tw:text-sm tw:text-foreground tw:outline-none"
        />
      </label>
      <div className="tw:flex tw:flex-none tw:items-center tw:gap-2 tw:px-1 tw:text-xs tw:font-medium tw:text-muted-foreground">
        {title ? <span className="tw:truncate">{title}</span> : null}
        <span className="tw:rounded tw:bg-muted tw:px-1.5 tw:py-0.5 tw:tabular-nums tw:text-foreground" data-testid="slicer-list-count">{shown.length}</span>
      </div>
      <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col tw:overflow-y-auto" role="group" aria-label={title || 'List'}>
        {shown.map((i) => {
          const on = chosen.includes(i.value);
          const n = amount(i.amount);
          return (
            <button
              key={i.value}
              type="button"
              aria-pressed={on}
              onClick={() => onPick(i.value)}
              data-testid="slicer-list-item"
              className={cn(
                'tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:gap-3 tw:rounded-lg tw:border-0 tw:px-1.5 tw:py-1.5 tw:text-left tw:transition-colors',
                on ? 'tw:bg-primary/10' : 'tw:bg-transparent tw:hover:bg-accent',
              )}
            >
              <span className="tw:flex tw:size-11 tw:flex-none tw:items-center tw:justify-center tw:rounded-lg tw:border tw:border-border tw:bg-background">
                <AssetIconView kind={i.icon} size={34} />
              </span>
              <span className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col">
                <span className={cn('tw:truncate tw:text-sm tw:text-foreground', on ? 'tw:font-bold' : 'tw:font-semibold')} data-testid="slicer-list-title">{i.title}</span>
                {i.subtitle ? <span className="tw:truncate tw:text-xs tw:text-muted-foreground">{i.subtitle}</span> : null}
              </span>
              {n !== null ? <span className="tw:flex-none tw:text-xs tw:tabular-nums tw:text-muted-foreground">{n}</span> : null}
              <ChevronRight className="tw:size-4 tw:flex-none tw:text-muted-foreground" />
            </button>
          );
        })}
        {!shown.length ? <div className="tw:px-1.5 tw:py-2 tw:text-xs tw:text-muted-foreground">Nothing found</div> : null}
      </div>
    </div>
  );
}
