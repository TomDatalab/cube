// The lane timeline on the canvas: a day from 00:00 to 24:00, each group (e.g. well) with its
// lanes (e.g. interrogators) and their bars styled by status, the time now, zoom, and groups that
// open and close.

import { useEffect, useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, Minus, Plus } from 'lucide-react';

import { cn } from '@/lib/utils';

import { formatValue, Row } from '../Schema/preview';
import type { ChartSpec } from './dashboards';
import { useDashboardFilters } from './filterContext';
import {
  BarKind, dayOfFilter, hourTicks, laneModel, localDay,
} from './lanes';
import type { Lookup } from './shape';

const ZOOMS = [1, 2, 4, 8];
const LABEL_WIDTH = 260;

const BAR_STYLE: Record<BarKind, string> = {
  done: 'tw:border-emerald-600 tw:bg-emerald-100 tw:text-emerald-900',
  scheduled: 'tw:border-indigo-400 tw:bg-indigo-50 tw:text-indigo-900',
  running: 'tw:border-amber-500 tw:bg-amber-100 tw:text-amber-900',
  other: 'tw:border-slate-400 tw:bg-slate-100 tw:text-slate-800',
};
// Scheduled bars are hatched, in their text color (currentColor).
const HATCH = 'repeating-linear-gradient(135deg, currentColor 0 2px, transparent 2px 8px)';
function Hatch() {
  return <span aria-hidden className="tw:pointer-events-none tw:absolute tw:inset-0 tw:text-indigo-300/70" style={{ background: HATCH }} />;
}
const SWATCH: Record<BarKind, string> = {
  done: 'tw:border-emerald-600 tw:bg-emerald-100',
  scheduled: 'tw:border-indigo-400 tw:bg-indigo-50',
  running: 'tw:border-amber-500 tw:bg-amber-300',
  other: 'tw:border-slate-400 tw:bg-slate-100',
};

const pad = (n: number) => String(n).padStart(2, '0');

/** The minutes since midnight now, kept in step every minute. */
function useNow(): { day: string; minutes: number } {
  const read = () => {
    const d = new Date();
    return { day: localDay(d), minutes: d.getHours() * 60 + d.getMinutes() };
  };
  const [now, setNow] = useState(read);
  useEffect(() => {
    const t = setInterval(() => setNow(read()), 60_000);
    return () => clearInterval(t);
  }, []);
  return now;
}

const pct = (minutes: number) => `${(minutes / 1440) * 100}%`;

export default function LaneTimeline({ chart, rows, look }: { chart: ChartSpec; rows: Row[]; look: Lookup }) {
  const { active } = useDashboardFilters();
  const now = useNow();
  const label = (f: string, v: unknown) => formatValue(v, look.type(f)) ?? String(v);
  const filterDay = dayOfFilter(active, chart.wells.start?.[0]);
  const model = useMemo(
    () => laneModel(rows, chart, label, filterDay, now.day),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [rows, chart, filterDay, now.day, look],
  );
  const [closed, setClosed] = useState<Set<string>>(() => new Set());
  const [zoom, setZoom] = useState(1);
  const ticks = hourTicks(zoom);
  const zi = ZOOMS.indexOf(zoom);
  const showNow = model.day === now.day;
  const lanes = model.groups.reduce((n, g) => n + g.lanes.length, 0);
  const grid = (
    <div className="tw:pointer-events-none tw:absolute tw:inset-0">
      {ticks.slice(1, -1).map((h) => (
        <span key={h} className="tw:absolute tw:inset-y-0 tw:border-l tw:border-border/70" style={{ left: pct(h * 60) }} />
      ))}
      {showNow ? <span className="tw:absolute tw:inset-y-0 tw:border-l-2 tw:border-dashed tw:border-amber-500" style={{ left: pct(now.minutes) }} data-testid="lane-now" /> : null}
    </div>
  );

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-2 tw:text-foreground" data-testid="lane-timeline">
      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-x-4 tw:gap-y-1 tw:text-xs">
        <span className="tw:text-muted-foreground" data-testid="lane-day">{model.day ?? ''}</span>
        {model.statuses.map((s) => (
          <span key={s.name} className="tw:flex tw:items-center tw:gap-1.5" data-testid="lane-legend-item">
            <span className={cn('tw:relative tw:size-3 tw:overflow-hidden tw:rounded-sm tw:border', SWATCH[s.kind])}>{s.kind === 'scheduled' ? <Hatch /> : null}</span>
            {s.name}
          </span>
        ))}
        <span className="tw:flex-1" />
        <button type="button" onClick={() => setClosed(new Set())} className="tw:cursor-pointer tw:border-0 tw:bg-transparent tw:text-xs tw:font-semibold tw:text-primary" data-testid="lane-expand-all">Expand all</button>
        <button type="button" onClick={() => setClosed(new Set(model.groups.map((g) => g.name)))} className="tw:cursor-pointer tw:border-0 tw:bg-transparent tw:text-xs tw:font-semibold tw:text-primary" data-testid="lane-collapse-all">Collapse all</button>
        <span className="tw:flex tw:items-center tw:gap-1 tw:rounded-md tw:border tw:border-border tw:px-1">
          <button type="button" aria-label="Zoom out" disabled={zi <= 0} onClick={() => setZoom(ZOOMS[Math.max(0, zi - 1)])} className="tw:flex tw:size-6 tw:cursor-pointer tw:items-center tw:justify-center tw:border-0 tw:bg-transparent tw:disabled:opacity-40" data-testid="lane-zoom-out"><Minus className="tw:size-3.5" /></button>
          <span className="tw:w-7 tw:text-center tw:font-semibold tw:tabular-nums" data-testid="lane-zoom">{zoom}×</span>
          <button type="button" aria-label="Zoom in" disabled={zi >= ZOOMS.length - 1} onClick={() => setZoom(ZOOMS[Math.min(ZOOMS.length - 1, zi + 1)])} className="tw:flex tw:size-6 tw:cursor-pointer tw:items-center tw:justify-center tw:border-0 tw:bg-transparent tw:disabled:opacity-40" data-testid="lane-zoom-in"><Plus className="tw:size-3.5" /></button>
        </span>
      </div>
      <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto tw:rounded-lg tw:border tw:border-border">
        <div style={{ width: `${zoom * 100}%`, minWidth: '100%' }} data-testid="lane-canvas">
          {/* The hours */}
          <div className="tw:sticky tw:top-0 tw:z-20 tw:flex tw:border-b tw:border-border tw:bg-muted">
            <div className="tw:sticky tw:left-0 tw:z-10 tw:flex-none tw:bg-muted tw:px-3 tw:py-2 tw:text-xs tw:font-semibold" style={{ width: LABEL_WIDTH }}>
              {chart.wells.lane?.[0] ? look.title(chart.wells.lane[0]) : ''}
            </div>
            <div className="tw:relative tw:h-8 tw:flex-1">
              {ticks.map((h) => (
                <span
                  key={h}
                  className="tw:absolute tw:top-2 tw:text-[11px] tw:tabular-nums tw:text-muted-foreground"
                  style={{ left: pct(h * 60), transform: h === 0 ? 'translateX(4px)' : h === 24 ? 'translateX(calc(-100% - 4px))' : 'translateX(-50%)' }}
                >
                  {`${pad(h)}:00`}
                </span>
              ))}
            </div>
          </div>
          {model.groups.map((g) => {
            const open = !closed.has(g.name);
            return (
              <div key={g.name} data-testid="lane-group">
                <div className="tw:flex tw:items-center tw:border-b tw:border-border tw:bg-muted/50">
                  <div className="tw:sticky tw:left-0 tw:z-10 tw:flex tw:flex-none tw:items-center tw:gap-2 tw:bg-muted/50 tw:px-2 tw:py-2 tw:backdrop-blur" style={{ width: LABEL_WIDTH }}>
                    <button
                      type="button"
                      aria-expanded={open}
                      aria-label={open ? 'Collapse' : 'Expand'}
                      onClick={() => setClosed((c) => {
                        const next = new Set(c);
                        if (next.has(g.name)) next.delete(g.name); else next.add(g.name);
                        return next;
                      })}
                      className="tw:flex tw:size-6 tw:flex-none tw:cursor-pointer tw:items-center tw:justify-center tw:rounded tw:border-0 tw:bg-transparent tw:hover:bg-accent"
                      data-testid="lane-group-toggle"
                    >
                      {open ? <ChevronDown className="tw:size-4" /> : <ChevronRight className="tw:size-4" />}
                    </button>
                    <span className="tw:truncate tw:text-sm tw:font-semibold tw:text-primary" data-testid="lane-group-name">{g.name}</span>
                    <span className="tw:flex-none tw:rounded-full tw:bg-primary/10 tw:px-2 tw:py-0.5 tw:text-[11px] tw:font-medium tw:text-primary">
                      {g.lanes.length} {g.lanes.length === 1 ? 'lane' : 'lanes'}
                    </span>
                  </div>
                  <span className="tw:sticky tw:left-[260px] tw:truncate tw:px-2 tw:text-xs tw:text-muted-foreground">{g.details}</span>
                </div>
                {open ? g.lanes.map((l) => (
                  <div key={l.name} className="tw:flex tw:border-b tw:border-border">
                    <div className="tw:sticky tw:left-0 tw:z-10 tw:flex tw:flex-none tw:flex-col tw:justify-center tw:gap-1 tw:bg-background tw:px-3 tw:py-2" style={{ width: LABEL_WIDTH }}>
                      <span className="tw:truncate tw:text-xs tw:font-semibold" data-testid="lane-name">{l.name}</span>
                      <span className="tw:flex tw:flex-wrap tw:gap-1">
                        {l.tags.map((t, i) => (
                          <span
                            key={`${t}-${i}`}
                            className={cn(
                              'tw:rounded tw:px-1.5 tw:py-0.5 tw:text-[10px] tw:font-semibold',
                              /operac|online|ok\b|active|ativo/i.test(t) ? 'tw:bg-emerald-100 tw:text-emerald-800' : /manut|mainten/i.test(t) ? 'tw:bg-amber-100 tw:text-amber-800' : /inativ|inactive|off/i.test(t) ? 'tw:bg-slate-200 tw:text-slate-700' : 'tw:bg-muted tw:text-foreground',
                            )}
                          >
                            {t}
                          </span>
                        ))}
                      </span>
                    </div>
                    <div className="tw:relative tw:min-h-14 tw:flex-1">
                      {grid}
                      {l.bars.map((b, i) => (
                        <div
                          key={i}
                          title={b.title}
                          data-testid="lane-bar"
                          data-kind={b.kind}
                          className={cn('tw:absolute tw:inset-y-2 tw:flex tw:items-center tw:justify-center tw:overflow-hidden tw:rounded-md tw:border tw:text-[11px] tw:font-semibold', b.kind === 'done' || b.kind === 'running' ? 'tw:border-l-[3px]' : '', BAR_STYLE[b.kind])}
                          style={{ left: pct(b.from), width: pct(Math.max(b.to - b.from, 0)) }}
                        >
                          {b.kind === 'scheduled' ? <Hatch /> : null}
                          <span className="tw:relative tw:truncate tw:px-1">{b.label}</span>
                        </div>
                      ))}
                    </div>
                  </div>
                )) : null}
              </div>
            );
          })}
          {!lanes ? <div className="tw:px-3 tw:py-6 tw:text-center tw:text-xs tw:text-muted-foreground">No rows</div> : null}
        </div>
      </div>
    </div>
  );
}
