import { ReactNode } from 'react';

import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { EmptyState, Field, SimpleSelect } from '@/components/kit';
import { cn } from '@/lib/utils';

import {
  CHART_LABELS, CHART_TYPES, ChartSpec, ChartType, DATE_RANGES, DateRange, emptyQuery, Granularity, GRANULARITIES,
} from './dashboards';
import { CubeMeta, Member } from './meta';

// The tabs on a chart's edge, and what each one edits.
export const EARS = ['cube', 'measures', 'dimensions', 'time', 'style'] as const;
export type Ear = (typeof EARS)[number];

export const EAR_LABELS: Record<Ear, string> = {
  cube: 'Cube',
  measures: 'Measures',
  dimensions: 'Dimensions',
  time: 'Time',
  style: 'Style',
};

/** The ears on a chart's right edge; the open one sticks out. */
export function EarTabs({ open, onOpen, className }: { open: Ear | null; onOpen: (ear: Ear) => void; className?: string }) {
  return (
    <div role="tablist" aria-orientation="vertical" aria-label="Chart settings" className={cn('tw:flex tw:flex-col tw:gap-1', className)}>
      {EARS.map((ear) => (
        <button
          key={ear}
          type="button"
          role="tab"
          aria-selected={open === ear}
          data-testid={`ear-${ear}`}
          onClick={(e) => {
            e.stopPropagation();
            onOpen(ear);
          }}
          className={cn(
            'tw:cursor-pointer tw:rounded-r-md tw:border tw:border-l-0 tw:border-border tw:px-1 tw:py-2 tw:text-[10px] tw:font-medium tw:uppercase tw:tracking-wide tw:shadow-sm',
            'tw:[writing-mode:vertical-rl]',
            open === ear
              ? 'tw:translate-x-0.5 tw:bg-primary tw:text-primary-foreground'
              : 'tw:bg-card tw:text-muted-foreground tw:hover:text-foreground'
          )}
        >
          {EAR_LABELS[ear]}
        </button>
      ))}
    </div>
  );
}

function MemberList({ members, chosen, onToggle, empty, disabled }: {
  members: Member[];
  chosen: string[];
  onToggle: (name: string) => void;
  empty: string;
  disabled?: boolean;
}) {
  if (!members.length) {
    return <EmptyState className="tw:py-4">{empty}</EmptyState>;
  }
  return (
    <ul className="tw:m-0 tw:flex tw:list-none tw:flex-col tw:gap-1 tw:p-0">
      {members.map((m) => {
        const id = `member-${m.name}`;
        return (
          <li key={m.name} className="tw:flex tw:items-center tw:gap-2 tw:text-sm">
            <Checkbox id={id} checked={chosen.includes(m.name)} disabled={disabled} onCheckedChange={() => onToggle(m.name)} />
            <label htmlFor={id} className="tw:cursor-pointer" title={m.name}>{m.title}</label>
          </li>
        );
      })}
    </ul>
  );
}

const toggle = (list: string[], name: string) => (list.includes(name) ? list.filter((n) => n !== name) : [...list, name]);

type Props = {
  ear: Ear;
  chart: ChartSpec;
  cubes: CubeMeta[] | null;
  metaError: string | null;
  readOnly: boolean;
  onChange: (chart: ChartSpec) => void;
};

/** The open ear's panel: edits one part of the chart. */
export function EarPanel({ ear, chart, cubes, metaError, readOnly, onChange }: Props) {
  const cube = cubes?.find((c) => c.name === chart.query.cube) ?? null;
  const setQuery = (query: Partial<ChartSpec['query']>) => onChange({ ...chart, query: { ...chart.query, ...query } });

  let body: ReactNode;
  if (metaError) {
    body = <p className="tw:text-sm tw:text-destructive">{metaError}</p>;
  } else if (!cubes) {
    body = <EmptyState className="tw:py-4">Loading the data model…</EmptyState>;
  } else if (ear === 'cube') {
    body = (
      <Field label="Cube or view">
        <SimpleSelect
          value={chart.query.cube ?? undefined}
          placeholder="Choose a cube"
          disabled={readOnly}
          options={cubes.map((c) => ({ value: c.name, label: c.title, group: c.kind === 'view' ? 'Views' : 'Cubes' }))}
          onChange={(name) => {
            // Another cube: its members only.
            if (name !== chart.query.cube) onChange({ ...chart, query: { ...emptyQuery(), cube: name ?? null } });
          }}
        />
        {!cubes.length ? <p className="tw:text-sm tw:text-muted-foreground">This workspace has no cubes you can query.</p> : null}
      </Field>
    );
  } else if (!cube) {
    body = <EmptyState className="tw:py-4">{chart.query.cube ? `Cube ${chart.query.cube} is not in the data model.` : 'Choose a cube first.'}</EmptyState>;
  } else if (ear === 'measures') {
    body = (
      <MemberList
        members={cube.measures}
        chosen={chart.query.measures}
        disabled={readOnly}
        empty="This cube has no measures."
        onToggle={(name) => setQuery({ measures: toggle(chart.query.measures, name) })}
      />
    );
  } else if (ear === 'dimensions') {
    body = (
      <MemberList
        members={cube.dimensions}
        chosen={chart.query.dimensions}
        disabled={readOnly}
        empty="This cube has no dimensions."
        onToggle={(name) => setQuery({ dimensions: toggle(chart.query.dimensions, name) })}
      />
    );
  } else if (ear === 'time') {
    const time = chart.query.timeDimension;
    body = (
      <div className="tw:flex tw:flex-col tw:gap-3">
        <Field label="Time dimension">
          <SimpleSelect
            value={time?.dimension}
            placeholder={cube.timeDimensions.length ? 'None' : 'No time dimension'}
            disabled={readOnly || !cube.timeDimensions.length}
            allowClear
            options={cube.timeDimensions.map((d) => ({ value: d.name, label: d.title }))}
            onChange={(dimension) => setQuery({
              timeDimension: dimension ? { dimension, granularity: time?.granularity ?? 'month', dateRange: time?.dateRange ?? 'All time' } : null,
            })}
          />
        </Field>
        {time ? (
          <>
            <Field label="Granularity">
              <SimpleSelect
                value={time.granularity ?? undefined}
                placeholder="None (filter only)"
                allowClear
                disabled={readOnly}
                options={GRANULARITIES.map((g) => ({ value: g, label: g[0].toUpperCase() + g.slice(1) }))}
                onChange={(g) => setQuery({ timeDimension: { ...time, granularity: (g as Granularity) ?? null } })}
              />
            </Field>
            <Field label="Date range">
              <SimpleSelect
                value={time.dateRange}
                disabled={readOnly}
                options={DATE_RANGES.map((r) => ({ value: r, label: r }))}
                onChange={(r) => setQuery({ timeDimension: { ...time, dateRange: (r as DateRange) ?? 'All time' } })}
              />
            </Field>
          </>
        ) : null}
      </div>
    );
  }

  if (ear === 'style') {
    body = (
      <div className="tw:flex tw:flex-col tw:gap-3">
        <Field label="Title" htmlFor="chart-title">
          <Input id="chart-title" value={chart.title} disabled={readOnly} onChange={(e) => onChange({ ...chart, title: e.target.value })} />
        </Field>
        <Field label="Chart type">
          <SimpleSelect
            value={chart.type}
            disabled={readOnly}
            options={CHART_TYPES.map((t) => ({ value: t, label: CHART_LABELS[t] }))}
            onChange={(t) => t && onChange({ ...chart, type: t as ChartType })}
          />
        </Field>
        <label className="tw:flex tw:items-center tw:gap-2 tw:text-sm">
          <Checkbox
            checked={chart.options.legend}
            disabled={readOnly}
            onCheckedChange={(v) => onChange({ ...chart, options: { ...chart.options, legend: v === true } })}
          />
          Legend
        </label>
        {['bar', 'area'].includes(chart.type) ? (
          <label className="tw:flex tw:items-center tw:gap-2 tw:text-sm">
            <Checkbox
              checked={chart.options.stacked}
              disabled={readOnly}
              onCheckedChange={(v) => onChange({ ...chart, options: { ...chart.options, stacked: v === true } })}
            />
            Stacked
          </label>
        ) : null}
      </div>
    );
  }

  return (
    <div data-testid={`ear-panel-${ear}`} className="tw:flex tw:flex-col tw:gap-3">
      <h3 className="tw:m-0 tw:text-sm tw:font-semibold">{EAR_LABELS[ear]}</h3>
      {body}
    </div>
  );
}
