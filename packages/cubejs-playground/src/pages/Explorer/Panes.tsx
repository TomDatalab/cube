import { ReactNode, useState } from 'react';
import {
  CalendarClock, ChevronDown, Database, GripVertical, Paintbrush, Sigma, Type, Wrench, X,
} from 'lucide-react';

import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { EmptyState, Field, SearchInput, SimpleSelect } from '@/components/kit';
import { cn } from '@/lib/utils';

import { DASHBOARD_PALETTES } from '../../QueryBuilderV2/utils/chart-colors';
import {
  ChartSpec, chartFields, changeVisual, DATE_RANGES, DateRange, Granularity, GRANULARITIES, LEGEND_POSITIONS,
  LegendPosition, MemberKind,
} from './dashboards';
import { CubeMeta, Member } from './meta';
import {
  PALETTE_IDS, PaletteId, VISUALS, VISUAL_BY_ID, VisualId, WellId, WellSpec,
} from './visuals';

export const VISUAL_DRAG = 'application/x-dashboard-visual';
export const FIELD_DRAG = 'application/x-dashboard-field';

export type PaneTab = 'build' | 'format';

const accepts = (well: WellSpec, kind: MemberKind | undefined) => (
  well.accepts === 'any' || (well.accepts === 'measure' ? kind === 'measure' : kind === 'dimension' || kind === 'time')
);

/** The chart with `field` in `well` (or the first well that takes it). */
export function addField(chart: ChartSpec, field: string, kind: MemberKind | undefined, well?: WellId): ChartSpec {
  const spec = VISUAL_BY_ID[chart.visual];
  const target = well
    ? spec.wells.find((w) => w.id === well && accepts(w, kind))
    : spec.wells.find((w) => accepts(w, kind) && (!w.max || (chart.wells[w.id] ?? []).length < w.max))
      ?? spec.wells.find((w) => accepts(w, kind));
  if (!target) return chart;
  const current = (chart.wells[target.id] ?? []).filter((f) => f !== field);
  const next = target.max && current.length >= target.max ? [...current.slice(1), field] : [...current, field];
  return { ...chart, wells: { ...chart.wells, [target.id]: next } };
}

export function removeField(chart: ChartSpec, field: string, well?: WellId): ChartSpec {
  const wells = { ...chart.wells };
  (Object.keys(wells) as WellId[]).forEach((k) => {
    if (!well || k === well) wells[k] = (wells[k] ?? []).filter((f) => f !== field);
  });
  return { ...chart, wells };
}

function PaneHeader({ icon, title, onClose }: { icon: ReactNode; title: string; onClose?: () => void }) {
  return (
    <div className="tw:flex tw:items-center tw:gap-2 tw:border-b tw:border-border tw:px-3 tw:py-2">
      <span className="tw:text-muted-foreground tw:[&_svg]:size-4">{icon}</span>
      <span className="tw:text-sm tw:font-semibold">{title}</span>
      {onClose ? (
        <button type="button" aria-label={`Close ${title}`} onClick={onClose} className="tw:ml-auto tw:cursor-pointer tw:rounded tw:p-0.5 tw:text-muted-foreground tw:hover:bg-accent">
          <X className="tw:size-4" />
        </button>
      ) : null}
    </div>
  );
}

function Section({ title, children, defaultOpen = true }: { title: string; children: ReactNode; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className="tw:border-b tw:border-border/60">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:justify-between tw:px-3 tw:py-2 tw:text-xs tw:font-semibold tw:uppercase tw:tracking-wide tw:text-muted-foreground tw:hover:text-foreground"
      >
        {title}
        <ChevronDown className={cn('tw:size-3.5 tw:transition-transform', !open && 'tw:-rotate-90')} />
      </button>
      {open ? <div className="tw:px-3 tw:pb-3">{children}</div> : null}
    </div>
  );
}

const kindIcon = (kind: MemberKind | undefined) => {
  if (kind === 'measure') return <Sigma className="tw:size-3.5 tw:text-primary" />;
  if (kind === 'time') return <CalendarClock className="tw:size-3.5 tw:text-muted-foreground" />;
  return <Type className="tw:size-3.5 tw:text-muted-foreground" />;
};

type VisualsProps = {
  chart: ChartSpec | null;
  readOnly: boolean;
  tab: PaneTab;
  onTab: (tab: PaneTab) => void;
  onAdd: (visual: VisualId) => void;
  onChange: (chart: ChartSpec) => void;
  kindOf: (field: string) => MemberKind | undefined;
  titleOf: (field: string) => string;
  cubes: CubeMeta[] | null;
};

/** Power BI's Visualizations pane: the visual types, then Build or Format for the selected one. */
export function VisualizationsPane({
  chart, readOnly, tab, onTab, onAdd, onChange, kindOf, titleOf, cubes,
}: VisualsProps) {
  const [over, setOver] = useState<WellId | null>(null);
  const spec = chart ? VISUAL_BY_ID[chart.visual] : null;
  const cube = cubes?.find((c) => c.name === chart?.cube);
  const timeFields = chart ? chartFields(chart).filter((f) => kindOf(f) === 'time') : [];

  return (
    <section className="tw:flex tw:w-[272px] tw:flex-none tw:flex-col tw:border-l tw:border-border tw:bg-card" aria-label="Visualizations" data-testid="pane-visualizations">
      <PaneHeader icon={<Paintbrush />} title="Visualizations" />
      <div className="tw:grid tw:grid-cols-6 tw:gap-1 tw:border-b tw:border-border tw:p-2" role="listbox" aria-label="Visual types">
        {VISUALS.map((v) => (
          <button
            key={v.id}
            type="button"
            role="option"
            aria-selected={chart?.visual === v.id}
            title={chart ? `${v.label} (click: change the selected visual)` : `${v.label} (drag onto the canvas, or click to add)`}
            disabled={readOnly}
            draggable={!readOnly}
            onDragStart={(e) => {
              e.dataTransfer.setData(VISUAL_DRAG, v.id);
              e.dataTransfer.setData('text/plain', v.id);
              (window as any).__dashboardDragType = v.id;
            }}
            onClick={() => (chart ? onChange(changeVisual(chart, v.id)) : onAdd(v.id))}
            data-testid={`visual-${v.id}`}
            className={cn(
              'tw:flex tw:aspect-square tw:cursor-pointer tw:items-center tw:justify-center tw:rounded tw:border tw:transition-colors tw:[&_svg]:size-[18px]',
              chart?.visual === v.id ? 'tw:border-primary tw:bg-primary/10 tw:text-primary' : 'tw:border-transparent tw:text-muted-foreground tw:hover:border-border tw:hover:bg-accent tw:hover:text-foreground'
            )}
          >
            {v.icon}
          </button>
        ))}
      </div>

      {!chart || !spec ? (
        <EmptyState className="tw:px-4">Select a visual on the canvas to build and format it, or add one above.</EmptyState>
      ) : (
        <>
          <div className="tw:flex tw:border-b tw:border-border" role="tablist">
            {(['build', 'format'] as PaneTab[]).map((t) => (
              <button
                key={t}
                type="button"
                role="tab"
                aria-selected={tab === t}
                onClick={() => onTab(t)}
                data-testid={`tab-${t}`}
                className={cn(
                  'tw:flex tw:flex-1 tw:cursor-pointer tw:items-center tw:justify-center tw:gap-1.5 tw:border-b-2 tw:py-2 tw:text-xs tw:font-medium',
                  tab === t ? 'tw:border-primary tw:text-foreground' : 'tw:border-transparent tw:text-muted-foreground tw:hover:text-foreground'
                )}
              >
                {t === 'build' ? <Wrench className="tw:size-3.5" /> : <Paintbrush className="tw:size-3.5" />}
                {t === 'build' ? 'Build visual' : 'Format visual'}
              </button>
            ))}
          </div>
          <div className="tw:flex-1 tw:overflow-y-auto" data-testid={`pane-${tab}`}>
            <div className="tw:px-3 tw:pt-2 tw:text-xs tw:text-muted-foreground">{spec.label}</div>
            {tab === 'build' ? (
              <>
                {spec.wells.map((well) => {
                  const fields = chart.wells[well.id] ?? [];
                  return (
                    <div
                      key={well.id}
                      className="tw:px-3 tw:py-2"
                      onDragOver={(e) => {
                        if (readOnly) return;
                        e.preventDefault();
                        setOver(well.id);
                      }}
                      onDragLeave={() => setOver(null)}
                      onDrop={(e) => {
                        e.preventDefault();
                        setOver(null);
                        const field = e.dataTransfer.getData(FIELD_DRAG);
                        if (field) onChange(addField(chart, field, kindOf(field), well.id));
                      }}
                      data-testid={`well-${well.id}`}
                    >
                      <div className="tw:mb-1 tw:text-xs tw:font-medium">
                        {well.label}
                        {well.required ? <span className="tw:text-destructive"> *</span> : null}
                      </div>
                      <div className={cn('tw:flex tw:min-h-9 tw:flex-col tw:gap-1 tw:rounded-md tw:border tw:border-dashed tw:p-1', over === well.id ? 'tw:border-primary tw:bg-primary/5' : 'tw:border-border')}>
                        {fields.map((f) => (
                          <div key={f} className="tw:flex tw:items-center tw:gap-1.5 tw:rounded tw:bg-muted tw:px-2 tw:py-1 tw:text-xs" data-testid={`chip-${f}`}>
                            {kindIcon(kindOf(f))}
                            <span className="tw:truncate" title={f}>{titleOf(f)}</span>
                            {readOnly ? null : (
                              <button type="button" aria-label={`Remove ${titleOf(f)}`} onClick={() => onChange(removeField(chart, f, well.id))} className="tw:ml-auto tw:cursor-pointer tw:text-muted-foreground tw:hover:text-destructive">
                                <X className="tw:size-3" />
                              </button>
                            )}
                          </div>
                        ))}
                        {!fields.length ? <span className="tw:px-1 tw:py-1 tw:text-[11px] tw:text-muted-foreground">Add data fields here</span> : null}
                      </div>
                    </div>
                  );
                })}
                <Section title="Time">
                  <div className="tw:flex tw:flex-col tw:gap-2">
                    {timeFields.length ? (
                      <Field label="Granularity">
                        <SimpleSelect
                          size="sm"
                          value={chart.time.granularity}
                          disabled={readOnly}
                          options={GRANULARITIES.map((g) => ({ value: g, label: g[0].toUpperCase() + g.slice(1) }))}
                          onChange={(g) => g && onChange({ ...chart, time: { ...chart.time, granularity: g as Granularity } })}
                        />
                      </Field>
                    ) : (
                      <Field label="Filter on">
                        <SimpleSelect
                          size="sm"
                          value={chart.time.filter ?? undefined}
                          placeholder={cube?.timeDimensions.length ? 'No time filter' : 'No time field'}
                          allowClear
                          disabled={readOnly || !cube?.timeDimensions.length}
                          options={(cube?.timeDimensions ?? []).map((d) => ({ value: d.name, label: d.title }))}
                          onChange={(f) => onChange({ ...chart, time: { ...chart.time, filter: f ?? null } })}
                        />
                      </Field>
                    )}
                    <Field label="Date range">
                      <SimpleSelect
                        size="sm"
                        value={chart.time.dateRange}
                        disabled={readOnly || (!timeFields.length && !chart.time.filter)}
                        options={DATE_RANGES.map((r) => ({ value: r, label: r }))}
                        onChange={(r) => r && onChange({ ...chart, time: { ...chart.time, dateRange: r as DateRange } })}
                      />
                    </Field>
                  </div>
                </Section>
              </>
            ) : (
              <FormatPane chart={chart} readOnly={readOnly} onChange={onChange} />
            )}
          </div>
        </>
      )}
    </section>
  );
}

function Toggle({ label, checked, disabled, onChange, testid }: { label: string; checked: boolean; disabled?: boolean; onChange: (v: boolean) => void; testid?: string }) {
  return (
    <label className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm">
      {label}
      <Switch checked={checked} disabled={disabled} onCheckedChange={onChange} data-testid={testid} />
    </label>
  );
}

function FormatPane({ chart, readOnly, onChange }: { chart: ChartSpec; readOnly: boolean; onChange: (c: ChartSpec) => void }) {
  const f = chart.format;
  const set = (patch: Partial<ChartSpec['format']>) => onChange({ ...chart, format: { ...f, ...patch } });
  return (
    <>
      <Section title="Title">
        <Toggle label="Show title" checked={f.showTitle} disabled={readOnly} onChange={(v) => set({ showTitle: v })} />
        <Input aria-label="Title text" value={chart.title} disabled={readOnly} onChange={(e) => onChange({ ...chart, title: e.target.value })} className="tw:mt-1 tw:h-8" />
      </Section>
      <Section title="Legend">
        <SimpleSelect
          size="sm"
          value={f.legend}
          disabled={readOnly}
          options={LEGEND_POSITIONS.map((p) => ({ value: p, label: p === 'none' ? 'Hidden' : p[0].toUpperCase() + p.slice(1) }))}
          onChange={(p) => p && set({ legend: p as LegendPosition })}
        />
      </Section>
      <Section title="Colors">
        <div className="tw:flex tw:flex-col tw:gap-1.5" role="radiogroup" aria-label="Palette">
          {PALETTE_IDS.map((p) => (
            <button
              key={p}
              type="button"
              role="radio"
              aria-checked={f.palette === p}
              disabled={readOnly}
              onClick={() => set({ palette: p as PaletteId })}
              className={cn('tw:flex tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:border tw:px-2 tw:py-1 tw:text-xs', f.palette === p ? 'tw:border-primary' : 'tw:border-border tw:hover:bg-accent')}
            >
              <span className="tw:w-14 tw:text-left tw:capitalize">{p}</span>
              <span className="tw:flex tw:flex-1 tw:overflow-hidden tw:rounded-sm">
                {DASHBOARD_PALETTES[p].slice(0, 8).map((c) => <span key={c} className="tw:h-3 tw:flex-1" style={{ background: c }} />)}
              </span>
            </button>
          ))}
        </div>
      </Section>
      <Section title="Visual">
        <Toggle label="Data labels" checked={f.labels} disabled={readOnly} onChange={(v) => set({ labels: v })} />
        <Toggle label="Gridlines" checked={f.grid} disabled={readOnly} onChange={(v) => set({ grid: v })} />
        <Toggle label="Smooth lines" checked={f.smooth} disabled={readOnly} onChange={(v) => set({ smooth: v })} />
        <Toggle label="Animation" checked={f.animate} disabled={readOnly} onChange={(v) => set({ animate: v })} testid="format-animate" />
        {chart.visual === 'gauge' ? (
          <Field label="Maximum (without a target)" htmlFor="gauge-max" className="tw:mt-2">
            <Input
              id="gauge-max"
              type="number"
              value={f.gaugeMax ?? ''}
              disabled={readOnly}
              onChange={(e) => set({ gaugeMax: e.target.value === '' ? null : Number(e.target.value) })}
              className="tw:h-8"
            />
          </Field>
        ) : null}
      </Section>
    </>
  );
}

type DataProps = {
  cubes: CubeMeta[] | null;
  error: string | null;
  chart: ChartSpec | null;
  readOnly: boolean;
  onChange: (chart: ChartSpec) => void;
  onClose: () => void;
};

/** Power BI's Data pane: the cube's fields, dragged into a well or ticked into the first that takes them. */
export function DataPane({ cubes, error, chart, readOnly, onChange, onClose }: DataProps) {
  const [search, setSearch] = useState('');
  const [browse, setBrowse] = useState<string | null>(null);
  const cubeName = chart?.cube ?? browse;
  const cube = cubes?.find((c) => c.name === cubeName) ?? null;
  const used = new Set(chart ? chartFields(chart) : []);
  const term = search.trim().toLowerCase();
  const match = (m: Member) => !term || m.title.toLowerCase().includes(term) || m.name.toLowerCase().includes(term);

  const group = (title: string, members: Member[], kind: MemberKind) => {
    const shown = members.filter(match);
    if (!shown.length) return null;
    return (
      <div className="tw:mb-2">
        <div className="tw:px-1 tw:py-1 tw:text-[11px] tw:font-semibold tw:uppercase tw:tracking-wide tw:text-muted-foreground">{title}</div>
        {shown.map((m) => (
          <div
            key={m.name}
            draggable={!readOnly}
            onDragStart={(e) => {
              e.dataTransfer.setData(FIELD_DRAG, m.name);
              e.dataTransfer.setData('text/plain', m.name);
            }}
            className="tw:group tw:flex tw:items-center tw:gap-1.5 tw:rounded tw:px-1 tw:py-0.5 tw:text-sm tw:hover:bg-accent"
            data-testid={`field-${m.name}`}
          >
            <GripVertical className="tw:size-3 tw:cursor-grab tw:text-muted-foreground/50 tw:group-hover:text-muted-foreground" />
            <Checkbox
              checked={used.has(m.name)}
              disabled={readOnly || !chart}
              aria-label={`Use ${m.title}`}
              onCheckedChange={(v) => {
                if (!chart) return;
                onChange(v === true ? addField(chart, m.name, kind) : removeField(chart, m.name));
              }}
            />
            {kindIcon(kind)}
            <span className="tw:truncate" title={m.name}>{m.title}</span>
          </div>
        ))}
      </div>
    );
  };

  return (
    <section className="tw:flex tw:w-60 tw:flex-none tw:flex-col tw:border-l tw:border-border tw:bg-card" aria-label="Data" data-testid="pane-data">
      <PaneHeader icon={<Database />} title="Data" onClose={onClose} />
      <div className="tw:flex tw:flex-col tw:gap-2 tw:border-b tw:border-border tw:p-2">
        {error ? <p className="tw:text-xs tw:text-destructive">{error}</p> : null}
        <SimpleSelect
          size="sm"
          value={cubeName ?? undefined}
          placeholder={cubes ? 'Choose a cube' : 'Loading…'}
          loading={!cubes && !error}
          disabled={readOnly && !!chart}
          options={(cubes ?? []).map((c) => ({ value: c.name, label: c.title, group: c.kind === 'view' ? 'Views' : 'Cubes' }))}
          onChange={(name) => {
            setBrowse(name ?? null);
            // Another cube: the chart starts over with its fields.
            if (chart && name !== chart.cube) onChange({ ...chart, cube: name ?? null, wells: {}, time: { ...chart.time, filter: null } });
          }}
        />
        <SearchInput value={search} onChange={setSearch} placeholder="Search fields" />
      </div>
      <div className="tw:flex-1 tw:overflow-y-auto tw:p-2">
        {cube ? (
          <>
            {group('Measures', cube.measures, 'measure')}
            {group('Dimensions', cube.dimensions, 'dimension')}
            {group('Time', cube.timeDimensions, 'time')}
          </>
        ) : (
          <EmptyState className="tw:py-6">{cubes && !cubes.length ? 'This workspace has no cubes you can query.' : 'Choose a cube to see its fields.'}</EmptyState>
        )}
      </div>
    </section>
  );
}
