import {
  ReactNode, useEffect, useRef, useState,
} from 'react';
import {
  ArrowDown, ArrowUp, BringToFront, CalendarClock, SendToBack, ChevronDown, Database, GalleryVerticalEnd, GripVertical, LayoutGrid, Paintbrush, Pencil, Plus, Sigma, Trash2, Type, Wrench, X, Zap,
} from 'lucide-react';

import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { Confirm, EmptyState, Field, SearchInput, SimpleSelect } from '@/components/kit';
import { cn } from '@/lib/utils';

import { DASHBOARD_PALETTES, TEXT_SWATCHES } from '../../QueryBuilderV2/utils/chart-colors';
import { Example, EXAMPLE_COUNT, EXAMPLES } from './examples';
import { Thumb } from './thumbs';
import { readImage } from './elements';
import {
  ALIGNS, BAR_SHAPES, LINE_HEIGHTS, TEXT_CASES, TEXT_FONTS, TEXT_SPACINGS, ChartSpec, defaultSlicer, SlicerSpec, toCubeQuery, chartFields, changeVisual, CURVES, DATE_RANGES, DateRange, defaultElement, EASINGS,
  EFFECT_SPEEDS, FILLS, Granularity, GRANULARITIES, IMAGE_FITS, TEXT_EFFECTS, LEGEND_ICONS, LEGEND_POSITIONS, LegendPosition, MemberKind, PIE_LABELS,
  TEXT_SIZES, TONES, TREND_STYLES, addPanel, containerOptions, moveToPanel, PANEL_ICONS, PanelSpec, removePanel, shiftPanel, STACK_SELECTORS, updatePanel,
  bringToFront, CANVAS_LAYOUTS, CARD_STYLES, sendToBack,
} from './dashboards';
import { BASEMAP_OPTIONS, MAP_OVERLAYS } from './basemaps';
import { CubeMeta, Member } from './meta';
import {
  joinKey, queryCubes, reachCount, slicerFields,
} from './filters';
import { useDashboardFilters } from './filterContext';
import { SourceDialog } from './SourceDialog';
import {
  Agg, AGGS, ColumnKind, COUNT_MEMBER, measureName, measureTitle, Source, sourceCubeName,
} from './sources';
import { Button } from '@/components/ui/button';
import {
  isBig, isElement, isFilter, LIST_FILTERS, TREE_FILTERS, PALETTE_IDS, PaletteId, VISUALS, VISUAL_BY_ID, VisualId, WellId, WellSpec,
} from './visuals';

export const VISUAL_DRAG = 'application/x-dashboard-visual';
export const FIELD_DRAG = 'application/x-dashboard-field';
// A visual of the canvas onto a filter's "Applies to" (it does not move the visual).
export const CHART_DRAG = 'application/x-dashboard-chart';

export type PaneTab = 'build' | 'format';

const accepts = (well: WellSpec, kind: MemberKind | undefined) => (
  well.accepts === 'any' || (well.accepts === 'measure' ? kind === 'measure' : kind === 'dimension' || kind === 'time')
);

/** The chart with `field` in `well` (or the first well that takes it). */
export function addField(chart: ChartSpec, field: string, kind: MemberKind | undefined, well?: WellId): ChartSpec {
  // A text box takes the field into its text, where its value shows.
  if (chart.visual === 'text' && chart.element) {
    const text = chart.element.text.trimEnd();
    return { ...chart, element: { ...chart.element, text: text ? `${text} {${field}}` : `{${field}}` } };
  }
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
  if (chart.visual === 'text' && chart.element) {
    const token = `{${field}}`;
    const text = chart.element.text.split(token).join('').replace(/ {2,}/g, ' ').trim();
    return { ...chart, element: { ...chart.element, text } };
  }
  const wells = { ...chart.wells };
  (Object.keys(wells) as WellId[]).forEach((k) => {
    if (!well || k === well) wells[k] = (wells[k] ?? []).filter((f) => f !== field);
  });
  return { ...chart, wells };
}

export function PaneHeader({ icon, title, onClose }: { icon: ReactNode; title: string; onClose?: () => void }) {
  return (
    <div className="tw:flex tw:items-center tw:gap-2 tw:border-b tw:border-border tw:px-3 tw:py-2">
      <span className="tw:text-primary tw:[&_svg]:size-4">{icon}</span>
      <span className="tw:text-sm tw:font-semibold">{title}</span>
      {onClose ? (
        <button type="button" aria-label={`Close ${title}`} onClick={onClose} className="tw:ml-auto tw:cursor-pointer tw:rounded tw:p-0.5 tw:text-muted-foreground tw:hover:bg-accent">
          <X className="tw:size-4" />
        </button>
      ) : null}
    </div>
  );
}

export function Section({ title, children, defaultOpen = true }: { title: string; children: ReactNode; defaultOpen?: boolean }) {
  const [open, setOpen] = useState(defaultOpen);
  return (
    <div className="tw:border-b tw:border-border/60">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
        className="tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:justify-between tw:px-3 tw:py-2 tw:text-xs tw:font-semibold tw:uppercase tw:tracking-wide tw:text-foreground/75 tw:hover:text-primary"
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
  if (kind === 'time') return <CalendarClock className="tw:size-3.5 tw:text-foreground/80" />;
  return <Type className="tw:size-3.5 tw:text-foreground/80" />;
};

type VisualsProps = {
  chart: ChartSpec | null;
  readOnly: boolean;
  tab: PaneTab;
  onTab: (tab: PaneTab) => void;
  onAdd: (visual: VisualId) => void;
  onExample: (example: Example) => void;
  onChange: (chart: ChartSpec) => void;
  kindOf: (field: string) => MemberKind | undefined;
  titleOf: (field: string) => string;
  cubes: CubeMeta[] | null;
  // Closes the pane; the dashboard's toolbar opens it again.
  onClose?: () => void;
  // The dashboard's visuals: what a filter reaches.
  charts?: ChartSpec[];
  // Replaces all the dashboard's visuals: a change that reaches past one (a panel removed with
  // its visuals, a visual moved into a panel).
  onCharts?: (charts: ChartSpec[]) => void;
};

const GALLERY_LABELS = { visuals: 'Visuals', bigData: 'Big data', examples: `Examples (${EXAMPLE_COUNT})` } as const;
const GALLERY_TITLES = {
  visuals: 'Visuals', bigData: 'Big data (uPlot: hundreds of thousands of points)', examples: `Chart examples (${EXAMPLE_COUNT})`,
} as const;

/** Power BI's Visualizations pane: the visual types, then Build or Format for the selected one. */
export function VisualizationsPane({
  chart, readOnly, tab, onTab, onAdd, onExample, onChange, kindOf, titleOf, cubes, onClose, charts = [], onCharts,
}: VisualsProps) {
  const [over, setOver] = useState<WellId | null>(null);
  const [gallery, setGallery] = useState<'visuals' | 'bigData' | 'examples'>(() => (chart && isBig(chart.visual) ? 'bigData' : 'visuals'));
  const spec = chart ? VISUAL_BY_ID[chart.visual] : null;
  const cube = cubes?.find((c) => c.name === chart?.cube);
  const timeFields = chart ? chartFields(chart).filter((f) => kindOf(f) === 'time') : [];

  return (
    <section className="tw:flex tw:w-[272px] tw:flex-none tw:flex-col tw:border-l tw:border-border tw:bg-card" aria-label="Visualizations" data-testid="pane-visualizations">
      <PaneHeader icon={<Paintbrush />} title="Visualizations" onClose={onClose} />
      <div className="tw:flex tw:gap-1 tw:border-b tw:border-border tw:px-2 tw:pt-2" role="tablist" aria-label="Pick from">
        {(['visuals', 'bigData', 'examples'] as const).map((g) => (
          <button
            key={g}
            type="button"
            role="tab"
            aria-selected={gallery === g}
            aria-label={GALLERY_LABELS[g]}
            title={GALLERY_TITLES[g]}
            data-testid={`gallery-${g}`}
            onClick={() => setGallery(g)}
            className={cn(
              'tw:-mb-px tw:cursor-pointer tw:rounded-t-md tw:border tw:px-2.5 tw:py-1 tw:text-xs tw:font-medium',
              gallery === g ? 'tw:border-border tw:border-b-card tw:bg-card tw:text-primary' : 'tw:border-transparent tw:text-foreground/70 tw:hover:text-primary'
            )}
          >
            {g === 'visuals' ? <LayoutGrid className="tw:size-4" /> : g === 'bigData' ? <Zap className="tw:size-4" /> : <GalleryVerticalEnd className="tw:size-4" />}
          </button>
        ))}
      </div>
      {gallery === 'examples' ? <ExampleList readOnly={readOnly} onPick={onExample} hasChart={Boolean(chart)} /> : null}
      <div className={cn('tw:grid tw:grid-cols-6 tw:gap-1 tw:border-b tw:border-border tw:p-2', gallery === 'examples' && 'tw:hidden')} role="listbox" aria-label="Visual types">
        {VISUALS.filter((v) => isBig(v.id) === (gallery === 'bigData')).map((v) => (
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
              chart?.visual === v.id ? 'tw:border-primary tw:bg-primary/15 tw:text-primary' : 'tw:border-transparent tw:text-primary/80 tw:hover:border-border tw:hover:bg-accent tw:hover:text-primary'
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
                aria-label={t === 'build' ? 'Build visual' : 'Format visual'}
                title={t === 'build' ? 'Build visual' : 'Format visual'}
                onClick={() => onTab(t)}
                data-testid={`tab-${t}`}
                className={cn(
                  'tw:flex tw:flex-1 tw:cursor-pointer tw:items-center tw:justify-center tw:gap-1.5 tw:border-b-2 tw:py-2 tw:text-xs tw:font-medium',
                  tab === t ? 'tw:border-primary tw:text-primary' : 'tw:border-transparent tw:text-foreground/70 tw:hover:text-primary'
                )}
              >
                {t === 'build' ? <Wrench className="tw:size-4" /> : <Paintbrush className="tw:size-4" />}
              </button>
            ))}
          </div>
          <div className="tw:flex-1 tw:overflow-y-auto" data-testid={`pane-${tab}`}>
            <div className="tw:px-3 tw:pt-2 tw:text-xs tw:text-muted-foreground">{spec.label}</div>
            {tab === 'build' && isElement(chart.visual) ? (
              <EmptyState className="tw:px-4">{chart.visual === 'text' ? 'Write in the text box (double-click) and style it in Format. Drag a measure or a dimension from the Data pane onto it, or write {Cube.field}, to show its value.' : 'An image has no data: choose it and fit it in Format.'}</EmptyState>
            ) : null}
            {tab === 'build' && !isElement(chart.visual) ? (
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
                {isFilter(chart.visual) ? <AppliesTo chart={chart} charts={charts} readOnly={readOnly} onChange={onChange} /> : null}
                {isFilter(chart.visual) ? <FilterReach chart={chart} charts={charts} cubes={cubes ?? null} kindOf={kindOf} /> : null}
                {isFilter(chart.visual) ? null : (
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
                )}
              </>
            ) : null}
            {tab === 'format' ? (
              <>
                {chart.visual === 'panelStack'
                  ? <StackFormat chart={chart} charts={charts} readOnly={readOnly} onChange={onChange} onCharts={onCharts} />
                  : <FormatPane chart={chart} readOnly={readOnly} onChange={onChange} cubes={cubes} />}
                {onCharts && charts.some((c) => c.visual === 'panelStack' && c.id !== chart.id)
                  ? <ContainerPicker chart={chart} charts={charts} readOnly={readOnly} onCharts={onCharts} />
                  : null}
              </>
            ) : null}
          </div>
        </>
      )}
    </section>
  );
}

/** The chart example gallery as icons, by category. */
function ExampleList({ readOnly, onPick, hasChart }: { readOnly: boolean; onPick: (e: Example) => void; hasChart: boolean }) {
  return (
    <div className="tw:max-h-[50vh] tw:overflow-y-auto tw:border-b tw:border-border tw:p-2" data-testid="example-list" role="listbox" aria-label="Examples">
      {EXAMPLES.map((g) => (
        <div key={g.category} className="tw:mb-1.5" role="group" aria-label={g.category} title={g.category} data-testid={`example-group-${g.category}`}>
          <div className="tw:mb-0.5 tw:flex tw:items-center tw:gap-1 tw:text-primary" aria-hidden="true">
            <span className="tw:[&_svg]:size-3">{VISUAL_BY_ID[g.examples[0].visual].icon}</span>
            <span className="tw:h-px tw:flex-1 tw:bg-border" />
          </div>
          <div className="tw:grid tw:grid-cols-6 tw:gap-1">
            {g.examples.map((x) => (
              <button
                key={x.name}
                type="button"
                role="option"
                aria-selected={false}
                aria-label={x.name}
                disabled={readOnly}
                title={`${g.category} · ${x.name}${x.hint ? `\n${x.hint}` : ''}\n${hasChart ? 'Click: the selected visual becomes it' : 'Click: add it'}`}
                onClick={() => onPick(x)}
                data-testid={`example-${x.name}`}
                className="tw:flex tw:aspect-square tw:cursor-pointer tw:items-center tw:justify-center tw:rounded tw:border tw:border-transparent tw:text-primary/80 tw:transition-colors tw:hover:border-primary/40 tw:hover:bg-primary/10 tw:hover:text-primary"
              >
                <Thumb visual={x.visual} format={x.format} multiX={x.hint === 'Two fields on the X-axis'} />
              </button>
            ))}
          </div>
        </div>
      ))}
    </div>
  );
}

function Toggle({
  label, checked, disabled, onChange, testid,
}: { label: string; checked: boolean; disabled?: boolean; onChange: (v: boolean) => void; testid?: string }) {
  return (
    <label className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm">
      {label}
      <Switch checked={checked} disabled={disabled} onCheckedChange={onChange} data-testid={testid} />
    </label>
  );
}

// The layers a map lays over its basemap, by group: on or off here, their
// opacity set on the map (its layers button) and saved from there.
function MapOverlayToggles({ value, disabled, onChange }: {
  value: Record<string, number>; disabled?: boolean; onChange: (v: Record<string, number>) => void;
}) {
  const groups = [...new Set(MAP_OVERLAYS.map((o) => o.group))];
  return (
    <div data-testid="format-map-overlays">
      {groups.map((g) => (
        <div key={g} className="tw:pt-1">
          <div className="tw:text-[11px] tw:font-medium tw:uppercase tw:tracking-wide tw:text-muted-foreground">{g}</div>
          {MAP_OVERLAYS.filter((o) => o.group === g).map((o) => (
            <Toggle
              key={o.key}
              label={o.label}
              checked={o.key in value}
              disabled={disabled}
              onChange={(on) => {
                const next = { ...value };
                if (on) next[o.key] = o.opacity; else delete next[o.key];
                onChange(next);
              }}
            />
          ))}
        </div>
      ))}
    </div>
  );
}

function Choice<T extends string | number>({
  label, value, options, disabled, onChange, testid,
}: { label: string; value: T; options: readonly (readonly [T, string])[]; disabled?: boolean; onChange: (v: T) => void; testid?: string }) {
  return (
    <div className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm" data-testid={testid}>
      <span className="tw:shrink-0">{label}</span>
      <SimpleSelect
        size="sm"
        className="tw:w-32"
        value={String(value)}
        disabled={disabled}
        options={options.map(([v, l]) => ({ value: String(v), label: l }))}
        onChange={(v) => {
          const hit = options.find(([o]) => String(o) === v);
          if (hit) onChange(hit[0]);
        }}
      />
    </div>
  );
}

function NumberField({
  label, value, disabled, onChange, placeholder, min,
}: { label: string; value: number | null; disabled?: boolean; onChange: (v: number | null) => void; placeholder?: string; min?: number }) {
  return (
    <label className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm">
      <span className="tw:shrink-0">{label}</span>
      <Input
        type="number"
        min={min}
        value={value ?? ''}
        placeholder={placeholder ?? 'Auto'}
        disabled={disabled}
        onChange={(e) => onChange(e.target.value === '' ? null : Number(e.target.value))}
        className="tw:h-8 tw:w-32"
      />
    </label>
  );
}

const CARTESIAN = new Set<VisualId>([
  'column', 'stackedColumn', 'percentColumn', 'bar', 'stackedBar', 'percentBar', 'line', 'area', 'stackedArea', 'percentArea',
  'rangeArea', 'combo', 'waterfall', 'pyramid', 'rangeBar', 'timeline', 'candlestick', 'boxPlot', 'scatter', 'bubble',
]);
const SERIES = new Set<VisualId>(['column', 'stackedColumn', 'percentColumn', 'bar', 'stackedBar', 'percentBar', 'line', 'area', 'stackedArea', 'percentArea', 'combo']);
const LINES = new Set<VisualId>(['line', 'area', 'stackedArea', 'percentArea', 'rangeArea', 'combo', 'radar']);
const BARS = new Set<VisualId>(['column', 'stackedColumn', 'percentColumn', 'bar', 'stackedBar', 'percentBar', 'combo', 'rangeBar', 'timeline', 'pyramid']);
const STACKED = new Set<VisualId>(['stackedColumn', 'stackedBar', 'stackedArea']);
const PIES = new Set<VisualId>(['pie', 'donut', 'twoLevelPie', 'radialBar', 'sunburst']);
const VERTICAL = new Set<VisualId>(['line', 'area', 'stackedArea', 'percentArea', 'combo', 'rangeArea']);
// What each visual draws, so the pane offers only options that change it (an option that does
// nothing reads as a chart that does not update).
// Categories down the side: the X-axis carries the values, so its label options do nothing.
const HORIZONTAL = new Set<VisualId>(['bar', 'stackedBar', 'percentBar', 'pyramid', 'timeline']);
// No legend drawn.
const NO_LEGEND = new Set<VisualId>(['card', 'filledMap', 'funnel', 'gauge', 'nightingale', 'sunburst', 'table', 'treemap', 'twoLevelPie', 'windRose']);
// No value labels drawn (the pies label their slices with Slice labels instead).
const NO_LABELS = new Set<VisualId>([
  'boxPlot', 'bubble', 'candlestick', 'card', 'donut', 'filledMap', 'gauge', 'nightingale', 'pie', 'pointMap', 'pyramid', 'rangeArea',
  'rangeBar', 'sunburst', 'table', 'timeline', 'twoLevelPie', 'windRose',
]);
const SLICE_LABELS = new Set<VisualId>(['pie', 'donut', 'twoLevelPie']);
const FILLED = new Set<VisualId>([
  'column', 'stackedColumn', 'percentColumn', 'bar', 'stackedBar', 'percentBar', 'area', 'stackedArea', 'percentArea', 'combo',
  'pie', 'donut', 'pyramid', 'rangeArea',
]);
// Bars drawn their own way (ranges, a pyramid): no shape or background options.
const PLAIN_BARS = new Set<VisualId>(['column', 'stackedColumn', 'percentColumn', 'bar', 'stackedBar', 'percentBar', 'combo']);
// Charts with their own marks, not series: no reference line.
const NO_REFERENCE = new Set<VisualId>(['boxPlot', 'bubble', 'candlestick', 'rangeArea', 'rangeBar', 'timeline', 'waterfall']);

/** A text box's or an image's Format. */
// A color: the theme's (Auto), a palette swatch, or any other from the picker.
const SWATCHES = TEXT_SWATCHES;

function ColorField({
  label, value, disabled, onChange, testid,
}: { label: string; value: string | null; disabled?: boolean; onChange: (v: string | null) => void; testid?: string }) {
  const swatch = (on: boolean) => cn(
    'tw:size-5 tw:cursor-pointer tw:rounded tw:border tw:border-border tw:p-0 tw:transition-shadow',
    on && 'tw:ring-2 tw:ring-primary tw:ring-offset-1 tw:ring-offset-card',
  );
  return (
    <div className="tw:flex tw:flex-col tw:gap-1.5 tw:py-1 tw:text-sm" data-testid={testid}>
      <span>{label}</span>
      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-1.5" role="radiogroup" aria-label={label}>
        <button
          type="button"
          role="radio"
          aria-checked={!value}
          disabled={disabled}
          onClick={() => onChange(null)}
          className={cn('tw:h-5 tw:cursor-pointer tw:rounded tw:border tw:border-border tw:px-1.5 tw:text-[11px]', !value ? 'tw:bg-primary tw:text-primary-foreground' : 'tw:bg-background')}
        >
          Auto
        </button>
        {SWATCHES.map((c) => (
          <button
            key={c}
            type="button"
            role="radio"
            aria-checked={value?.toLowerCase() === c}
            aria-label={c}
            title={c}
            disabled={disabled}
            onClick={() => onChange(c)}
            className={swatch(value?.toLowerCase() === c)}
            style={{ background: c }}
          />
        ))}
        <label className={cn('tw:relative', swatch(Boolean(value) && !SWATCHES.includes(value!.toLowerCase())))} title="Other color" style={{ background: 'conic-gradient(red, yellow, lime, aqua, blue, magenta, red)' }}>
          <input
            type="color"
            aria-label={`${label}: other`}
            value={value ?? SWATCHES[0]}
            disabled={disabled}
            onChange={(ev) => onChange(ev.target.value)}
            className="tw:absolute tw:inset-0 tw:size-full tw:cursor-pointer tw:opacity-0"
          />
        </label>
      </div>
    </div>
  );
}

function ElementFormat({
  chart, readOnly, onChange, cubes,
}: { chart: ChartSpec; readOnly: boolean; onChange: (c: ChartSpec) => void; cubes: CubeMeta[] | null }) {
  const e = chart.element ?? defaultElement();
  const set = (patch: Partial<typeof e>) => onChange({ ...chart, element: { ...e, ...patch } });
  const [error, setError] = useState<string | null>(null);
  const textRef = useRef<HTMLTextAreaElement>(null);
  // Where the caret was in the text, so a picked field lands there.
  const caret = useRef<number | null>(null);
  const off = readOnly;
  // A field goes in at the caret, or at the end.
  const insertField = (field: string) => {
    const token = `{${field}}`;
    const at = caret.current ?? e.text.length;
    const before = e.text.slice(0, at);
    const after = e.text.slice(at);
    const pad = before && !/\s$/.test(before) ? ' ' : '';
    set({ text: `${before}${pad}${token}${after}` });
    caret.current = at + pad.length + token.length;
  };
  const members = (cubes ?? []).flatMap((c) => [
    ...c.measures.map((m) => ({ value: m.name, label: `${c.title} › ${m.title} (measure)` })),
    ...[...c.dimensions, ...c.timeDimensions].map((m) => ({ value: m.name, label: `${c.title} › ${m.title}` })),
  ]);
  if (chart.visual === 'text') {
    return (
      <>
        <Section title="Text">
          <textarea
            ref={textRef}
            onSelect={(ev) => { caret.current = (ev.target as HTMLTextAreaElement).selectionStart; }}
            aria-label="Text"
            value={e.text}
            disabled={off}
            onChange={(ev) => set({ text: ev.target.value })}
            rows={4}
            className="tw:w-full tw:rounded-md tw:border tw:border-input tw:bg-transparent tw:px-2 tw:py-1 tw:text-sm"
            data-testid="element-text-input"
          />
          <div className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm" data-testid="text-insert-field">
            <span className="tw:shrink-0">Insert field</span>
            <SimpleSelect
              size="sm"
              className="tw:w-40"
              value=""
              placeholder={members.length ? 'Measure or dimension' : 'No model yet'}
              disabled={off || !members.length}
              options={members}
              onChange={(v) => v && insertField(v)}
            />
          </div>
          <p className="tw:mb-1 tw:text-xs tw:text-muted-foreground">
            A field shows its value: a measure its total, a dimension its values. Write
            {' '}
            <code>{'{Cube.field}'}</code>
            , pick one here, or drag one from the Data pane onto the box.
          </p>
        </Section>
        <Section title="Font">
          <Choice
            label="Font"
            value={e.font}
            disabled={off}
            testid="text-font"
            options={TEXT_FONTS.map((x) => [x, { sans: 'Sans', serif: 'Serif', mono: 'Monospace', condensed: 'Condensed', rounded: 'Rounded' }[x]] as const)}
            onChange={(x) => set({ font: x })}
          />
          <Choice label="Size" value={e.fontSize} disabled={off} options={TEXT_SIZES.map((x) => [x, `${x}px`] as const)} onChange={(x) => set({ fontSize: x })} />
          <Toggle label="Bold" checked={e.bold} disabled={off} onChange={(x) => set({ bold: x })} />
          <Toggle label="Italic" checked={e.italic} disabled={off} onChange={(x) => set({ italic: x })} />
          <Toggle label="Underline" checked={e.underline} disabled={off} onChange={(x) => set({ underline: x })} />
          <Toggle label="Strikethrough" checked={e.strike} disabled={off} onChange={(x) => set({ strike: x })} />
          <Choice label="Case" value={e.case} disabled={off} options={TEXT_CASES.map((x) => [x, { none: 'As written', upper: 'UPPERCASE', lower: 'lowercase', capitalize: 'Capitalize' }[x]] as const)} onChange={(x) => set({ case: x })} />
          <Toggle label="Shadow" checked={e.shadow} disabled={off} onChange={(x) => set({ shadow: x })} />
        </Section>
        <Section title="Color">
          <ColorField label="Font color" value={e.color} disabled={off} testid="text-color" onChange={(x) => set({ color: x })} />
          {e.color ? null : (
            <Choice label="Theme color" value={e.tone} disabled={off} options={TONES.map((x) => [x, { foreground: 'Text', muted: 'Subtle', primary: 'Accent' }[x]] as const)} onChange={(x) => set({ tone: x })} />
          )}
          <Toggle label="Background" checked={e.background} disabled={off} onChange={(x) => set({ background: x })} />
          {e.background ? <ColorField label="Background color" value={e.backgroundColor} disabled={off} testid="text-background-color" onChange={(x) => set({ backgroundColor: x })} /> : null}
        </Section>
        <Section title="Layout">
          <Choice label="Align" value={e.align} disabled={off} options={ALIGNS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ align: x })} />
          <Choice label="Vertical" value={e.valign} disabled={off} options={[['top', 'Top'], ['middle', 'Middle'], ['bottom', 'Bottom']] as const} onChange={(x) => set({ valign: x })} />
          <Choice label="Letter spacing" value={e.spacing} disabled={off} options={TEXT_SPACINGS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ spacing: x })} />
          <Choice label="Line spacing" value={e.lineHeight} disabled={off} options={LINE_HEIGHTS.map((x) => [x, { 1: 'Single', 1.2: 'Normal', 1.5: '1.5 lines', 2: 'Double' }[x]] as const)} onChange={(x) => set({ lineHeight: x })} />
        </Section>
        <Section title="Effect">
          <Choice
            label="Effect"
            value={e.effect}
            disabled={off}
            testid="text-effect"
            options={TEXT_EFFECTS.map((x) => [x, {
              none: 'None', ticker: 'Ticker', typewriter: 'Typewriter', fadeIn: 'Fade in', slideUp: 'Slide up', pulse: 'Pulse', shimmer: 'Shimmer', glow: 'Glow',
            }[x]] as const)}
            onChange={(x) => set({ effect: x })}
          />
          <Choice label="Speed" value={e.speed} disabled={off || e.effect === 'none'} options={EFFECT_SPEEDS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ speed: x })} />
          {e.effect === 'ticker' ? (
            <Choice label="Direction" value={e.direction} disabled={off} options={[['left', 'To the left'], ['right', 'To the right']] as const} onChange={(x) => set({ direction: x })} />
          ) : null}
        </Section>
        <Section title="Card">
          <Toggle label="Show title" checked={chart.format.showTitle} disabled={off} onChange={(x) => onChange({ ...chart, format: { ...chart.format, showTitle: x } })} />
        </Section>
      </>
    );
  }
  return (
    <>
      <Section title="Image">
        {e.image ? <img src={e.image.src} alt={e.alt} className="tw:mb-2 tw:max-h-24 tw:w-full tw:rounded tw:border tw:border-border tw:object-contain" /> : null}
        <label className={cn('tw:flex tw:cursor-pointer tw:items-center tw:justify-center tw:rounded-md tw:border tw:border-dashed tw:border-border tw:px-2 tw:py-2 tw:text-xs tw:text-primary tw:hover:bg-accent', off && 'tw:pointer-events-none tw:opacity-50')}>
          {e.image ? `Replace ${e.image.name}` : 'Choose an image (PNG, JPEG, GIF, WebP, SVG; up to 2 MB)'}
          <input
            type="file"
            accept="image/png,image/jpeg,image/gif,image/webp,image/svg+xml"
            className="tw:hidden"
            disabled={off}
            data-testid="format-image-file"
            onChange={async (ev) => {
              const file = ev.target.files?.[0];
              if (!file) return;
              try {
                const image = await readImage(file);
                setError(null);
                set({ image, alt: e.alt || file.name.replace(/\.[^.]+$/, '') });
              } catch (err: any) {
                setError(err.message);
              }
            }}
          />
        </label>
        {error ? <p className="tw:mt-1 tw:text-xs tw:text-destructive">{error}</p> : null}
        <Choice label="Fit" value={e.fit} disabled={off} options={IMAGE_FITS.map((x) => [x, { contain: 'Whole image', cover: 'Fill, crop', fill: 'Stretch' }[x]] as const)} onChange={(x) => set({ fit: x })} />
        <label className="tw:flex tw:flex-col tw:gap-1 tw:py-1 tw:text-sm">
          Description
          <Input aria-label="Image description" value={e.alt} disabled={off} onChange={(ev) => set({ alt: ev.target.value })} className="tw:h-8" />
        </label>
        <label className="tw:flex tw:flex-col tw:gap-1 tw:py-1 tw:text-sm">
          Link (opens in the viewer)
          <Input aria-label="Image link" placeholder="https://" value={e.link} disabled={off} onChange={(ev) => set({ link: ev.target.value.trim() })} className="tw:h-8" />
        </label>
        {e.link && !/^https?:\/\//i.test(e.link) ? <p className="tw:text-xs tw:text-destructive">Only http(s) links are kept.</p> : null}
      </Section>
      <Section title="Card">
        <Toggle label="Show title" checked={chart.format.showTitle} disabled={off} onChange={(x) => onChange({ ...chart, format: { ...chart.format, showTitle: x } })} />
      </Section>
    </>
  );
}

/** The visuals a filter narrows: dropped here from the canvas (or picked), none for every visual
 * that joins its field. */
function AppliesTo({
  chart, charts, readOnly, onChange,
}: { chart: ChartSpec; charts: ChartSpec[]; readOnly: boolean; onChange: (c: ChartSpec) => void }) {
  const [over, setOver] = useState(false);
  const s = chart.slicer ?? defaultSlicer(chart.visual);
  const byId = new Map(charts.map((c) => [c.id, c]));
  const targets = s.targets.filter((id) => byId.has(id));
  const name = (c: ChartSpec) => c.title || VISUAL_BY_ID[c.visual].label;
  const set = (next: string[]) => onChange({ ...chart, slicer: { ...s, targets: next } });
  const add = (id: string) => {
    if (id && id !== chart.id && byId.has(id) && !targets.includes(id)) set([...targets, id]);
  };
  const others = charts.filter((c) => c.id !== chart.id && !targets.includes(c.id) && !isElement(c.visual));
  return (
    <div className="tw:px-3 tw:py-2" data-testid="filter-applies-to">
      <div className="tw:mb-1 tw:text-xs tw:font-medium">Applies to</div>
      <div
        onDragOver={(e) => {
          if (readOnly || !e.dataTransfer.types.includes(CHART_DRAG)) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = 'link';
          setOver(true);
        }}
        onDragLeave={() => setOver(false)}
        onDrop={(e) => {
          setOver(false);
          const id = e.dataTransfer.getData(CHART_DRAG);
          if (!id) return;
          e.preventDefault();
          add(id);
        }}
        className={cn('tw:flex tw:min-h-9 tw:flex-col tw:gap-1 tw:rounded-md tw:border tw:border-dashed tw:p-1', over ? 'tw:border-primary tw:bg-primary/5' : 'tw:border-border')}
        data-testid="applies-to-drop"
      >
        {targets.map((id) => {
          const c = byId.get(id)!;
          return (
            <div key={id} className="tw:flex tw:items-center tw:gap-1.5 tw:rounded tw:bg-muted tw:px-2 tw:py-1 tw:text-xs" data-testid={`target-${id}`}>
              <span className="tw:flex tw:text-primary/80 tw:[&_svg]:size-3.5">{VISUAL_BY_ID[c.visual].icon}</span>
              <span className="tw:truncate" title={name(c)}>{name(c)}</span>
              {readOnly ? null : (
                <button type="button" aria-label={`Remove ${name(c)}`} onClick={() => set(targets.filter((t) => t !== id))} className="tw:ml-auto tw:cursor-pointer tw:text-muted-foreground tw:hover:text-destructive">
                  <X className="tw:size-3" />
                </button>
              )}
            </div>
          );
        })}
        {!targets.length ? (
          <span className="tw:px-1 tw:py-1 tw:text-[11px] tw:leading-relaxed tw:text-muted-foreground">
            Every visual that joins its field. To choose, drag visuals here by their title (or the filter icon on their toolbar).
          </span>
        ) : null}
      </div>
      {readOnly || !others.length ? null : (
        <SimpleSelect
          size="sm"
          className="tw:mt-1.5"
          value={undefined}
          placeholder="Add a visual"
          options={others.map((c) => ({ value: c.id, label: name(c) }))}
          onChange={(id) => id && add(id)}
        />
      )}
      {targets.length && !readOnly ? (
        <button type="button" onClick={() => set([])} className="tw:mt-1 tw:cursor-pointer tw:text-[11px] tw:text-muted-foreground tw:underline-offset-2 tw:hover:text-foreground tw:hover:underline">
          Back to every visual that joins it
        </button>
      ) : null}
    </div>
  );
}

/** How many of the dashboard's visuals a filter narrows (the server says which cubes join). */
function FilterReach({
  chart, charts, cubes, kindOf,
}: { chart: ChartSpec; charts: ChartSpec[]; cubes: CubeMeta[] | null; kindOf: (f: string) => MemberKind | undefined }) {
  const { joins } = useDashboardFilters();
  const field = slicerFields(chart)[0];
  const [count, setCount] = useState<{ reached: number; missed: number } | null>(null);
  const key = JSON.stringify([field, chart.slicer?.targets, chart.slicer?.byName, charts.map((c) => [c.id, c.wells, c.visual])]);
  useEffect(() => {
    if (!field) return undefined;
    let live = true;
    const queries = charts.map((c) => toCubeQuery(c, kindOf)).filter((q): q is Record<string, any> => Boolean(q));
    const sure = new Map<string, boolean>();
    Promise.all(queries.map((q) => {
      const qc = queryCubes(q);
      return joins(qc, field).then((ok) => sure.set(joinKey(qc, field.split('.')[0]), ok));
    })).then(() => {
      if (live) setCount(reachCount(chart, charts, cubes, kindOf, (qc, cube) => sure.get(joinKey(qc, cube)) === true));
    });
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key, cubes, joins]);
  if (!field || !count) return null;
  const { reached, missed } = count;
  return (
    <div className="tw:mx-3 tw:my-2 tw:rounded-md tw:border tw:border-border tw:bg-muted/40 tw:px-2.5 tw:py-2 tw:text-[11px] tw:leading-relaxed" data-testid="filter-reach">
      Narrows {reached} visual{reached === 1 ? '' : 's'} on this dashboard.
      {missed ? ` ${missed} ${chart.slicer?.targets.length ? 'of those it applies to' : ''} cannot join its field and stay as they are.`.replace('  ', ' ') : ''}
    </div>
  );
}

/** A filter's behavior and the selection it opens with. */
function SlicerFormat({ chart, readOnly, onChange }: { chart: ChartSpec; readOnly: boolean; onChange: (c: ChartSpec) => void }) {
  const { selections } = useDashboardFilters();
  const s = chart.slicer ?? defaultSlicer(chart.visual);
  const set = (patch: Partial<SlicerSpec>) => onChange({ ...chart, slicer: { ...s, ...patch } });
  const current = selections[chart.id];
  const f = chart.format;
  return (
    <>
      <Section title="Title">
        <Toggle label="Show title" checked={f.showTitle} disabled={readOnly} onChange={(x) => onChange({ ...chart, format: { ...f, showTitle: x } })} />
        {f.showTitle ? (
          <Field label="Title">
            <Input value={chart.title} disabled={readOnly} onChange={(e) => onChange({ ...chart, title: e.target.value })} className="tw:h-8 tw:text-xs" />
          </Field>
        ) : null}
      </Section>
      {LIST_FILTERS.has(chart.visual) ? (
        <Section title="Selection">
          <Toggle label="Many values" checked={s.multi} disabled={readOnly} onChange={(x) => set({ multi: x })} />
          {TREE_FILTERS.has(chart.visual) ? null : <Toggle label={'"All" choice'} checked={s.selectAll} disabled={readOnly} onChange={(x) => set({ selectAll: x })} />}
        </Section>
      ) : null}
      {chart.visual === 'slicerButtons' ? (
        <Section title="Layout">
          <Choice label="Buttons" value={s.orientation} disabled={readOnly} options={[['horizontal', 'Horizontal'], ['vertical', 'Vertical']]} onChange={(o) => set({ orientation: o })} />
          <Choice label="Style" value={s.style} disabled={readOnly} options={[['chips', 'Chips'], ['segmented', 'Segmented bar']]} onChange={(o) => set({ style: o })} />
        </Section>
      ) : null}
      {chart.visual === 'slicerToggle' ? (
        <Section title="Value">
          <Field label="Value it turns on">
            <Input value={s.toggleValue} disabled={readOnly} onChange={(e) => set({ toggleValue: e.target.value || 'true' })} className="tw:h-8 tw:text-xs" data-testid="slicer-toggle-value" />
          </Field>
          <p className="tw:text-[11px] tw:leading-relaxed tw:text-muted-foreground">The button shows the title; on, the dashboard keeps the rows whose field has this value.</p>
        </Section>
      ) : null}
      {chart.visual === 'slicerDate' ? (
        <Section title="Layout">
          <Toggle label="Previous / next day and Today" checked={s.stepper} disabled={readOnly} onChange={(x) => set({ stepper: x })} testid="slicer-stepper-toggle" />
        </Section>
      ) : null}
      <Section title="Reach">
        <Toggle label="Same-named fields" checked={s.byName} disabled={readOnly} onChange={(x) => set({ byName: x })} testid="slicer-by-name" />
        <p className="tw:text-[11px] tw:leading-relaxed tw:text-muted-foreground">
          A visual that cannot join this field is filtered on its own field of the same name (e.g. bacia in every cube).
          Only for fields that mean the same thing everywhere.
        </p>
      </Section>
      <Section title="Default">
        <div className="tw:flex tw:flex-col tw:gap-2 tw:text-[11px] tw:text-muted-foreground">
          <span>{s.defaults ? 'The dashboard opens with a saved selection.' : 'The dashboard opens with nothing selected.'}</span>
          <div className="tw:flex tw:gap-1.5">
            <Button size="sm" variant="outline" disabled={readOnly || !current} onClick={() => set({ defaults: current ?? null })} data-testid="slicer-save-default">Use current selection</Button>
            {s.defaults ? <Button size="sm" variant="ghost" disabled={readOnly} onClick={() => set({ defaults: null })}>Clear</Button> : null}
          </div>
        </div>
      </Section>
    </>
  );
}

const SELECTOR_LABELS: Record<(typeof STACK_SELECTORS)[number], string> = { horizontal: 'Tabs on top', vertical: 'Rail on the left', none: 'None' };
const ICON_LABELS: Record<PanelSpec['icon'], string> = {
  none: 'No icon', map: 'Map', gantt: 'Timeline', calendar: 'Calendar', server: 'Server', layers: 'Layers', chart: 'Chart',
  table: 'Table', list: 'List', home: 'Home', gauge: 'Gauge', settings: 'Settings',
};

/** A panel stack's Format: its panels (name, icon, order), how they are picked, which opens first. */
export function StackFormat({
  chart, charts, readOnly, onChange, onCharts,
}: { chart: ChartSpec; charts: ChartSpec[]; readOnly: boolean; onChange: (c: ChartSpec) => void; onCharts?: (c: ChartSpec[]) => void }) {
  const s = chart.stack!;
  const f = chart.format;
  const count = (panelId: string) => charts.filter((c) => c.parent?.stack === chart.id && c.parent.panel === panelId).length;
  return (
    <>
      <Section title="Title">
        <Toggle label="Show title" checked={f.showTitle} disabled={readOnly} onChange={(x) => onChange({ ...chart, format: { ...f, showTitle: x } })} />
        <Input aria-label="Title text" value={chart.title} disabled={readOnly} onChange={(e) => onChange({ ...chart, title: e.target.value })} className="tw:mt-1 tw:h-8" />
      </Section>
      <Section title="Selector">
        <Choice
          label="Panels picked by"
          value={s.selector}
          disabled={readOnly}
          options={STACK_SELECTORS.map((v) => [v, SELECTOR_LABELS[v]] as const)}
          onChange={(v) => onChange({ ...chart, stack: { ...s, selector: v } })}
          testid="stack-selector-choice"
        />
        <Choice
          label="Opens on"
          value={s.active}
          disabled={readOnly}
          options={s.panels.map((p) => [p.id, p.title] as const)}
          onChange={(v) => onChange({ ...chart, stack: { ...s, active: v } })}
          testid="stack-default-panel"
        />
      </Section>
      <Section title="Panels">
        <div className="tw:flex tw:flex-col tw:gap-1.5">
          {s.panels.map((p, i) => (
            <div key={p.id} className="tw:flex tw:flex-col tw:gap-1 tw:rounded-md tw:border tw:border-border tw:p-1.5" data-testid="stack-panel-row">
              <div className="tw:flex tw:items-center tw:gap-1">
                <Input aria-label={`Panel ${i + 1} name`} value={p.title} disabled={readOnly} onChange={(e) => onChange(updatePanel(chart, p.id, { title: e.target.value }))} className="tw:h-7 tw:flex-1 tw:text-xs" />
                <Button size="icon" variant="ghost" className="tw:size-7" aria-label="Move up" disabled={readOnly || i === 0} onClick={() => onChange(shiftPanel(chart, p.id, -1))}><ArrowUp className="tw:size-3.5" /></Button>
                <Button size="icon" variant="ghost" className="tw:size-7" aria-label="Move down" disabled={readOnly || i === s.panels.length - 1} onClick={() => onChange(shiftPanel(chart, p.id, 1))}><ArrowDown className="tw:size-3.5" /></Button>
                <Button
                  size="icon"
                  variant="ghost"
                  className="tw:size-7"
                  aria-label="Remove panel"
                  title={count(p.id) ? `Removes the panel and its ${count(p.id)} visual(s)` : 'Removes the panel'}
                  data-testid="stack-remove-panel"
                  disabled={readOnly || s.panels.length <= 1 || !onCharts}
                  onClick={() => onCharts?.(removePanel(charts, chart.id, p.id))}
                >
                  <Trash2 className="tw:size-3.5" />
                </Button>
              </div>
              <div className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:text-[11px] tw:text-muted-foreground">
                <span>{count(p.id)} visual(s)</span>
                <SimpleSelect
                  size="sm"
                  className="tw:w-28"
                  value={p.icon}
                  disabled={readOnly}
                  options={PANEL_ICONS.map((v) => ({ value: v, label: ICON_LABELS[v] }))}
                  onChange={(v) => v && onChange(updatePanel(chart, p.id, { icon: v as PanelSpec['icon'] }))}
                />
              </div>
              <div className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:text-[11px] tw:text-muted-foreground" data-testid="stack-panel-layout">
                <span>Layout</span>
                <SimpleSelect
                  size="sm"
                  className="tw:w-32"
                  value={p.layout ?? 'grid'}
                  disabled={readOnly}
                  options={CANVAS_LAYOUTS.map((v) => ({ value: v, label: LAYOUT_LABELS[v] }))}
                  onChange={(v) => v && onChange(updatePanel(chart, p.id, { layout: v as PanelSpec['layout'] }))}
                />
              </div>
            </div>
          ))}
          <Button size="sm" variant="outline" disabled={readOnly} onClick={() => onChange(addPanel(chart))} data-testid="stack-add-panel">
            <Plus className="tw:size-3.5" /> Add panel
          </Button>
        </div>
      </Section>
    </>
  );
}

const CARD_LABELS: Record<(typeof CARD_STYLES)[number], string> = { solid: 'Solid', translucent: 'See-through', none: 'None' };
const LAYOUT_LABELS: Record<(typeof CANVAS_LAYOUTS)[number], string> = { grid: 'Grid', free: 'Free (overlap)' };

/** Where a visual sits: on the canvas or in a panel of a stack. */
export function ContainerPicker({
  chart, charts, readOnly, onCharts,
}: { chart: ChartSpec; charts: ChartSpec[]; readOnly: boolean; onCharts: (c: ChartSpec[]) => void }) {
  const options = containerOptions(charts, chart.id);
  const here = chart.parent ? `${chart.parent.stack}/${chart.parent.panel}` : '';
  return (
    <Section title="Placement">
      <Field label="Shown in">
        <SimpleSelect
          size="sm"
          value={here || '__canvas'}
          disabled={readOnly}
          options={options.map((o) => ({ value: o.value || '__canvas', label: o.label }))}
          onChange={(v) => {
            const hit = options.find((o) => (o.value || '__canvas') === v);
            if (hit && hit.value !== here) onCharts(moveToPanel(charts, chart.id, hit.ref));
          }}
        />
      </Field>
      {/* On a free canvas visuals lie over each other: which is in front, and its card. */}
      <div className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm">
        <span>Order</span>
        <span className="tw:flex tw:gap-1">
          <Button size="sm" variant="outline" disabled={readOnly} onClick={() => onCharts(bringToFront(charts, chart.id))} data-testid="bring-to-front" title="In front of the visuals it overlaps">
            <BringToFront className="tw:size-3.5" /> Front
          </Button>
          <Button size="sm" variant="outline" disabled={readOnly} onClick={() => onCharts(sendToBack(charts, chart.id))} data-testid="send-to-back" title="Behind the visuals it overlaps">
            <SendToBack className="tw:size-3.5" /> Back
          </Button>
        </span>
      </div>
      <div className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:py-1 tw:text-sm">
        <span>Card</span>
        <span className="tw:flex tw:overflow-hidden tw:rounded-md tw:border tw:border-border">
          {CARD_STYLES.map((v) => (
            <button
              key={v}
              type="button"
              disabled={readOnly}
              aria-pressed={chart.format.card === v}
              onClick={() => onCharts(charts.map((c) => (c.id === chart.id ? { ...c, format: { ...c.format, card: v } } : c)))}
              data-testid={`card-style-${v}`}
              className={cn('tw:cursor-pointer tw:border-0 tw:px-2 tw:py-1 tw:text-xs', chart.format.card === v ? 'tw:bg-primary tw:text-primary-foreground' : 'tw:bg-background tw:text-foreground tw:hover:bg-accent')}
            >
              {CARD_LABELS[v]}
            </button>
          ))}
        </span>
      </div>
    </Section>
  );
}

function FormatPane({
  chart, readOnly, onChange, cubes,
}: { chart: ChartSpec; readOnly: boolean; onChange: (c: ChartSpec) => void; cubes?: CubeMeta[] | null }) {
  if (isFilter(chart.visual)) return <SlicerFormat chart={chart} readOnly={readOnly} onChange={onChange} />;
  if (isElement(chart.visual)) return <ElementFormat chart={chart} readOnly={readOnly} onChange={onChange} cubes={cubes ?? null} />;
  const f = chart.format;
  const v = chart.visual;
  const set = (patch: Partial<ChartSpec['format']>) => onChange({ ...chart, format: { ...f, ...patch } });
  const off = readOnly;
  // No category labels along X: categories down the side (horizontal bars, a line chart laid
  // out vertically) or numbers on both axes (scatter, bubble).
  const sideways = HORIZONTAL.has(v) || (VERTICAL.has(v) && f.vertical) || v === 'scatter' || v === 'bubble';
  return (
    <>
      <Section title="Title">
        <Toggle label="Show title" checked={f.showTitle} disabled={off} onChange={(x) => set({ showTitle: x })} />
        <Input aria-label="Title text" value={chart.title} disabled={off} onChange={(e) => onChange({ ...chart, title: e.target.value })} className="tw:mt-1 tw:h-8" />
      </Section>
      {isBig(v) ? null : (
      <Section title={NO_LEGEND.has(v) ? 'Tooltip' : 'Legend and tooltip'}>
        {NO_LEGEND.has(v) ? null : (
          <>
            <Choice label="Legend" value={f.legend} disabled={off} options={LEGEND_POSITIONS.map((p) => [p, p === 'none' ? 'Hidden' : p[0].toUpperCase() + p.slice(1)] as const)} onChange={(x) => set({ legend: x as LegendPosition })} />
            <Choice label="Legend icon" value={f.legendIcon} disabled={off || f.legend === 'none'} options={LEGEND_ICONS.map((p) => [p, p[0].toUpperCase() + p.slice(1)] as const)} onChange={(x) => set({ legendIcon: x })} />
          </>
        )}
        <Choice label="Tooltip" value={f.tooltip} disabled={off} options={[['card', 'Card'], ['default', 'Simple'], ['none', 'Hidden']] as const} onChange={(x) => set({ tooltip: x })} />
      </Section>
      )}
      <Section title="Colors">
        <div className="tw:flex tw:flex-col tw:gap-1.5" role="radiogroup" aria-label="Palette">
          {PALETTE_IDS.map((p) => (
            <button
              key={p}
              type="button"
              role="radio"
              aria-checked={f.palette === p}
              disabled={off}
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
        {FILLED.has(v) ? (
          <Choice label="Fill" value={f.fill} disabled={off} options={FILLS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ fill: x })} />
        ) : null}
        {v === 'card' && !(chart.wells.axis ?? []).length ? (
          <p className="tw:mt-1.5 tw:text-xs tw:text-muted-foreground">The palette colors the trend: put a field in Trend axis.</p>
        ) : null}
      </Section>
      {(NO_LABELS.has(v) && !SLICE_LABELS.has(v)) || isBig(v) ? null : (
        <Section title="Data labels">
          {NO_LABELS.has(v) ? null : <Toggle label="Show values" checked={f.labels} disabled={off} onChange={(x) => set({ labels: x })} />}
          {(BARS.has(v) || LINES.has(v)) && !NO_LABELS.has(v) ? <Toggle label="On a background" checked={f.labelBackground} disabled={off || !f.labels} onChange={(x) => set({ labelBackground: x })} /> : null}
          {SLICE_LABELS.has(v) ? (
            <Choice label="Slice labels" value={f.pieLabel} disabled={off} options={PIE_LABELS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ pieLabel: x })} />
          ) : null}
        </Section>
      )}
      {CARTESIAN.has(v) ? (
        <Section title="Axes">
          <Toggle label="Gridlines" checked={f.grid} disabled={off} onChange={(x) => set({ grid: x })} />
          <Toggle label="Axis titles" checked={f.axisTitles} disabled={off} onChange={(x) => set({ axisTitles: x })} />
          {sideways ? null : (
          <Choice
            label="X labels"
            value={f.xInterval}
            disabled={off}
            testid="format-x-interval"
            options={[
              ['preserveStart', 'Keep first'],
              ['preserveEnd', 'Keep last'],
              ['preserveStartEnd', 'Keep both ends'],
              ['equidistantPreserveStart', 'Even, from first'],
              ['equidistantPreserveEnd', 'Even, from last'],
              [0, 'Every one'],
              [1, 'Every 2nd'],
              [2, 'Every 3rd'],
              [3, 'Every 4th'],
            ] as const}
            onChange={(x) => set({ xInterval: x })}
          />
          )}
          {!sideways && typeof f.xInterval === 'string' ? (
            <NumberField label="Min label gap" value={f.minTickGap} min={0} placeholder="16" disabled={off} onChange={(x) => set({ minTickGap: x ?? 0 })} />
          ) : null}
          {sideways ? null : <Choice label="X angle" value={f.xAngle} disabled={off} options={[[0, 'Straight'], [-45, 'Tilted']] as const} onChange={(x) => set({ xAngle: x })} />}
          <NumberField label="Value min" value={f.yMin} disabled={off} onChange={(x) => set({ yMin: x })} />
          <NumberField label="Value max" value={f.yMax} disabled={off} onChange={(x) => set({ yMax: x })} />
          {SERIES.has(v) && v !== 'combo' ? <Toggle label="Second axis (last series)" checked={f.biaxial} disabled={off} onChange={(x) => set({ biaxial: x })} /> : null}
          {VERTICAL.has(v) ? <Toggle label="Vertical layout" checked={f.vertical} disabled={off} onChange={(x) => set({ vertical: x })} /> : null}
        </Section>
      ) : null}
      {LINES.has(v) ? (
        <Section title="Lines">
          <Choice label="Curve" value={f.curve} disabled={off} options={CURVES.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ curve: x })} />
          {v === 'rangeArea' ? null : (
            <>
              <Choice label="Markers" value={f.dots} disabled={off} options={[['none', 'None'], ['dot', 'Dots'], ['ring', 'Rings']] as const} onChange={(x) => set({ dots: x })} />
              <Toggle label="Dashed" checked={f.dashed} disabled={off} onChange={(x) => set({ dashed: x })} />
            </>
          )}
          <Toggle label="Connect gaps" checked={f.connectNulls} disabled={off} onChange={(x) => set({ connectNulls: x })} />
          {v === 'area' ? <Toggle label="Color by sign" checked={f.fillByValue} disabled={off} onChange={(x) => set({ fillByValue: x })} /> : null}
          {v === 'combo' ? <Choice label="Line values as" value={f.comboLine} disabled={off} options={[['line', 'Line'], ['area', 'Area']] as const} onChange={(x) => set({ comboLine: x })} /> : null}
        </Section>
      ) : null}
      {BARS.has(v) ? (
        <Section title="Bars">
          {PLAIN_BARS.has(v) ? <Choice label="Shape" value={f.barShape} disabled={off} options={BAR_SHAPES.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ barShape: x })} /> : null}
          {v === 'pyramid' ? null : <Toggle label="Background" checked={f.barBackground} disabled={off} onChange={(x) => set({ barBackground: x })} />}
          <NumberField label="Minimum height" value={f.minBarHeight} min={0} placeholder="0" disabled={off} onChange={(x) => set({ minBarHeight: x ?? 0 })} />
          {STACKED.has(v) ? <Toggle label="Stack by sign" checked={f.stackBySign} disabled={off} onChange={(x) => set({ stackBySign: x })} /> : null}
        </Section>
      ) : null}
      {CARTESIAN.has(v) ? (
        <Section title="Analytics">
          {NO_REFERENCE.has(v) ? null : <Choice label="Reference line" value={f.reference} disabled={off} options={[['none', 'None'], ['average', 'Average'], ['max', 'Maximum'], ['min', 'Minimum'], ['zero', 'Zero'], ['value', 'Target']] as const} onChange={(x) => set({ reference: x })} />}
          {!NO_REFERENCE.has(v) && f.reference === 'value' ? <NumberField label="Target" value={f.referenceValue} disabled={off} onChange={(x) => set({ referenceValue: x })} placeholder="Value" /> : null}
          {SERIES.has(v) || v === 'scatter' || v === 'bubble' ? <Toggle label="Trend line" checked={f.trendLine} disabled={off} onChange={(x) => set({ trendLine: x })} /> : null}
          {v === 'scatter' || v === 'bubble' ? <Toggle label="Join the points" checked={f.jointLine} disabled={off} onChange={(x) => set({ jointLine: x })} /> : null}
          {v !== 'scatter' && v !== 'bubble' ? <Toggle label="Zoom (drag on the chart)" checked={f.zoom} disabled={off} onChange={(x) => set({ zoom: x })} /> : null}
          {v !== 'scatter' && v !== 'bubble' && !sideways ? <Toggle label="Brush (range slider)" checked={f.brush} disabled={off} onChange={(x) => set({ brush: x })} /> : null}
        </Section>
      ) : null}
      {PIES.has(v) ? (
        <Section title="Slices">
          <Choice label="Angle" value={f.pieAngle} disabled={off} options={[['full', 'Full circle'], ['half', 'Half circle']] as const} onChange={(x) => set({ pieAngle: x })} />
          <NumberField label="Gap" value={f.padAngle} min={0} placeholder="0" disabled={off} onChange={(x) => set({ padAngle: x ?? 0 })} />
          <NumberField label="Corner radius" value={f.cornerRadius} min={0} placeholder="0" disabled={off} onChange={(x) => set({ cornerRadius: x ?? 0 })} />
          {v === 'donut' ? <Toggle label="Grow on hover" checked={f.activeShape} disabled={off} onChange={(x) => set({ activeShape: x })} /> : null}
        </Section>
      ) : null}
      {v === 'gauge' ? (
        <Section title="Gauge">
          <Choice label="Style" value={f.gaugeStyle} disabled={off} options={[['arc', 'Arc'], ['needle', 'Needle']] as const} onChange={(x) => set({ gaugeStyle: x })} />
          <NumberField label="Maximum" value={f.gaugeMax} disabled={off} onChange={(x) => set({ gaugeMax: x })} />
        </Section>
      ) : null}
      {v === 'radar' ? (
        <Section title="Radar">
          <NumberField label="Scale maximum" value={f.radarMax} disabled={off} onChange={(x) => set({ radarMax: x })} />
          <Choice label="Markers" value={f.dots} disabled={off} options={[['none', 'None'], ['dot', 'Dots']] as const} onChange={(x) => set({ dots: x })} />
        </Section>
      ) : null}
      {v === 'treemap' ? (
        <Section title="Tiles">
          <NumberField label="Gap" value={f.treemapGap} min={0} placeholder="0" disabled={off} onChange={(x) => set({ treemapGap: x ?? 0 })} />
        </Section>
      ) : null}
      {v === 'filledMap' || v === 'pointMap' ? (
        <Section title="Map">
          <Choice
            label="Basemap"
            value={f.basemap}
            disabled={off}
            testid="format-basemap"
            options={BASEMAP_OPTIONS.map((b) => [b.key, b.label] as const)}
            onChange={(x) => set({ basemap: x })}
          />
          <Toggle label="Layer switcher on the map" checked={f.mapLayerSwitch} disabled={off} onChange={(x) => set({ mapLayerSwitch: x })} />
          <MapOverlayToggles value={f.mapOverlays} disabled={off} onChange={(x) => set({ mapOverlays: x })} />
          {v === 'filledMap' ? (
            <Choice label="Region" value={f.mapRegion} disabled={off} testid="format-map-region" options={[['auto', 'Automatic'], ['world', 'World'], ['brazil', 'Brazil']] as const} onChange={(x) => set({ mapRegion: x })} />
          ) : (
            <>
              <Choice
                label="Draw"
                value={f.mapDraw}
                disabled={off}
                testid="format-map-draw"
                options={[['points', 'Points'], ['routes', 'Routes'], ['both', 'Routes and points']] as const}
                onChange={(x) => set({ mapDraw: x })}
              />
              {f.mapDraw !== 'points' ? (
                <NumberField label="Route width" value={f.routeWidth} min={1} placeholder="3" disabled={off} onChange={(x) => set({ routeWidth: x ?? 3 })} />
              ) : null}
              {f.mapDraw !== 'routes' ? (
                <>
                  <Toggle label="Clusters" checked={f.clusters} disabled={off} onChange={(x) => set({ clusters: x })} />
                  <NumberField label="Bubble size" value={f.bubbleMax} min={4} placeholder="24" disabled={off || f.clusters} onChange={(x) => set({ bubbleMax: x ?? 24 })} />
                </>
              ) : null}
              <Toggle label="Popup on click" checked={f.mapPopup} disabled={off} onChange={(x) => set({ mapPopup: x })} />
              <Toggle label="Blink markers" checked={f.mapBlink} disabled={off} onChange={(x) => set({ mapBlink: x })} />
              <Choice
                label="Route layer"
                value={f.pathStyle}
                disabled={off}
                testid="format-path-style"
                options={[['line', 'Lines'], ['outline', 'Outlines (closed, dashed)']] as const}
                onChange={(x) => set({ pathStyle: x })}
              />
              <NumberField label="Join groups under zoom" value={f.clusterZoom} min={0} placeholder="8" disabled={off} onChange={(x) => set({ clusterZoom: x ?? 8 })} />
              <Toggle label="Map / Satellite switch" checked={f.mapQuickSwitch} disabled={off} onChange={(x) => set({ mapQuickSwitch: x })} />
              <Toggle label="Pointer coordinates" checked={f.mapCoords} disabled={off} onChange={(x) => set({ mapCoords: x })} />
              <NumberField label="Outline fill (%)" value={f.outlineFill} min={0} placeholder="8" disabled={off} onChange={(x) => set({ outlineFill: Math.min(x ?? 8, 100) })} />
              <NumberField label="Secondary points from zoom" value={f.subZoom} min={0} placeholder="9" disabled={off} onChange={(x) => set({ subZoom: x ?? 9 })} />
              <NumberField label="Covered on the left (%)" value={f.mapInsetLeft} min={0} placeholder="0" disabled={off} onChange={(x) => set({ mapInsetLeft: Math.min(x ?? 0, 60) })} />
            </>
          )}
          <p className="tw:text-xs tw:text-muted-foreground">
            {v === 'filledMap'
              ? 'Location takes countries (English or Portuguese names, ISO codes) or Brazil\'s states (names, UF) and regions.'
              : 'Latitude and Longitude take fields in degrees. Route joins the points of each route in Order; a point whose Markers field is set is a marker (Blink markers makes it pulse), and a click shows its Popup fields. The Route layer wells draw routes from another cube under the points (e.g. the cables under the events), or outlines (e.g. fields). Icon draws an asset per point (FPSO, fixed, semi-submersible, onshore, well) with its Label; points of one Group join with their count under the zoom set.'}
          </p>
        </Section>
      ) : null}
      {v === 'card' ? (
        <Section title="Trend">
          <Choice label="Tiny chart" value={f.trendStyle} disabled={off} options={TREND_STYLES.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ trendStyle: x })} />
          <p className="tw:text-xs tw:text-muted-foreground">Put a field in Trend axis to draw it.</p>
        </Section>
      ) : null}
      {v === 'filledMap' || v === 'pointMap' || isBig(v) ? null : (
        <Section title="Animation">
          <Toggle label="Animate" checked={f.animate} disabled={off} onChange={(x) => set({ animate: x })} testid="format-animate" />
          <Choice label="Speed" value={f.duration} disabled={off || !f.animate} options={[['fast', 'Fast'], ['normal', 'Normal'], ['slow', 'Slow']] as const} onChange={(x) => set({ duration: x })} />
          <Choice label="Easing" value={f.easing} disabled={off || !f.animate} options={EASINGS.map((x) => [x, x] as const)} onChange={(x) => set({ easing: x })} />
          <Toggle label="When scrolled into view" checked={f.animateOnScroll} disabled={off || !f.animate} onChange={(x) => set({ animateOnScroll: x })} />
        </Section>
      )}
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
  // The dashboard's connection sources (sources.ts), and how to change them.
  basePath?: string;
  workspaceId?: string;
  sources?: Source[];
  onAddSource?: (source: Source) => void;
  onUpdateSource?: (source: Source) => void;
  onRemoveSource?: (id: string) => void;
  // How many visuals read a source.
  sourceUses?: (id: string) => number;
};

const nativeSelect = 'tw:h-6 tw:rounded tw:border tw:border-border tw:bg-background tw:px-1 tw:text-xs';

/** A source's fields: each column with its kind, and a measure per number column with its aggregation. */
function SourceFields({
  source, chart, readOnly, term, onChange, onUpdateSource,
}: {
  source: Source;
  chart: ChartSpec | null;
  readOnly: boolean;
  term: string;
  onChange: (chart: ChartSpec) => void;
  onUpdateSource?: (source: Source) => void;
}) {
  const cube = sourceCubeName(source.id);
  const used = new Set(chart ? chartFields(chart) : []);
  const [aggs, setAggs] = useState<Record<string, Agg>>({});
  const shown = source.columns.filter((c) => !term || c.name.toLowerCase().includes(term));
  // The aggregation of a column in the chart, else the one picked, else sum.
  const aggOf = (column: string): Agg => (
    AGGS.find((a) => used.has(measureName(source.id, column, a))) ?? aggs[column] ?? 'sum'
  );
  const toggle = (member: string, kind: MemberKind, on: boolean) => {
    if (chart) onChange(on ? addField({ ...chart, cube }, member, kind) : removeField(chart, member));
  };
  const row = (key: string, testid: string, member: string, kind: MemberKind, label: ReactNode, extra?: ReactNode) => (
    <div
      key={key}
      draggable={!readOnly}
      onDragStart={(e) => {
        e.dataTransfer.setData(FIELD_DRAG, member);
        e.dataTransfer.setData('text/plain', member);
      }}
      className="tw:group tw:flex tw:items-center tw:gap-1.5 tw:rounded tw:px-1 tw:py-0.5 tw:text-sm tw:hover:bg-accent"
      data-testid={testid}
    >
      <GripVertical className="tw:size-3 tw:cursor-grab tw:text-muted-foreground/50 tw:group-hover:text-muted-foreground" />
      <Checkbox
        checked={used.has(member)}
        disabled={readOnly || !chart}
        aria-label={`Use ${member}`}
        onCheckedChange={(v) => toggle(member, kind, v === true)}
      />
      {kindIcon(kind)}
      <span className="schema-tree-label tw:truncate" title={member}>{label}</span>
      {extra ? <span className="tw:ml-auto tw:flex-none">{extra}</span> : null}
    </div>
  );
  const heading = (title: string) => (
    <div className="tw:px-1 tw:py-1 tw:text-[11px] tw:font-semibold tw:uppercase tw:tracking-wide tw:text-primary">{title}</div>
  );
  const numbers = shown.filter((c) => c.kind === 'number');
  return (
    <>
      <div className="tw:mb-2">
        {heading('Measures')}
        {!term || 'count of rows'.includes(term)
          ? row('__count', `field-${cube}.${COUNT_MEMBER}`, `${cube}.${COUNT_MEMBER}`, 'measure', 'Count of rows')
          : null}
        {numbers.map((c) => {
          const agg = aggOf(c.name);
          const member = measureName(source.id, c.name, agg);
          return row(`m-${c.name}`, `measure-${c.name}`, member, 'measure', measureTitle(c.name, agg), (
            <select
              className={nativeSelect}
              value={agg}
              disabled={readOnly}
              aria-label={`Aggregation of ${c.name}`}
              data-testid={`agg-${c.name}`}
              onChange={(e) => {
                const next = e.target.value as Agg;
                setAggs((a) => ({ ...a, [c.name]: next }));
                // In the chart already: the field takes the new aggregation in place.
                if (chart && used.has(member)) {
                  const wells = Object.fromEntries(Object.entries(chart.wells).map(([w, fields]) => [
                    w, (fields ?? []).map((f) => (f === member ? measureName(source.id, c.name, next) : f)),
                  ]));
                  onChange({ ...chart, wells });
                }
              }}
            >
              {AGGS.map((a) => <option key={a} value={a}>{a === 'count_distinct' ? 'distinct' : a}</option>)}
            </select>
          ));
        })}
      </div>
      <div className="tw:mb-2">
        {heading('Columns')}
        {shown.map((c) => row(`c-${c.name}`, `field-${cube}.${c.name}`, `${cube}.${c.name}`, c.kind === 'time' ? 'time' : 'dimension', c.name, readOnly ? (
          <span className="schema-tree-column-type">{c.kind}</span>
        ) : (
          <select
            className={nativeSelect}
            value={c.kind}
            aria-label={`Kind of ${c.name}`}
            data-testid={`kind-${c.name}`}
            onChange={(e) => onUpdateSource?.({
              ...source,
              columns: source.columns.map((x) => (x.name === c.name ? { ...x, kind: e.target.value as ColumnKind } : x)),
            })}
          >
            {(['text', 'number', 'time'] as ColumnKind[]).map((k) => <option key={k} value={k}>{k}</option>)}
          </select>
        )))}
      </div>
    </>
  );
}

/** Power BI's Data pane: the cube's fields, dragged into a well or ticked into the first that takes them. */
export function DataPane({
  cubes, error, chart, readOnly, onChange, onClose,
  basePath, workspaceId, sources = [], onAddSource, onUpdateSource, onRemoveSource, sourceUses,
}: DataProps) {
  const [search, setSearch] = useState('');
  const [browse, setBrowse] = useState<string | null>(null);
  const [dialog, setDialog] = useState<'add' | 'edit' | null>(null);
  const cubeName = chart?.cube ?? browse;
  const cube = cubes?.find((c) => c.name === cubeName) ?? null;
  const source = cube?.kind === 'source' ? sources.find((x) => sourceCubeName(x.id) === cube.name) ?? null : null;
  const canEditSources = !readOnly && !!onAddSource && !!basePath && !!workspaceId;
  const remove = () => {
    if (!source) return;
    setBrowse(null);
    onRemoveSource?.(source.id);
  };
  const used = new Set(chart ? chartFields(chart) : []);
  const term = search.trim().toLowerCase();
  const match = (m: Member) => !term || m.title.toLowerCase().includes(term) || m.name.toLowerCase().includes(term);

  const group = (title: string, members: Member[], kind: MemberKind) => {
    const shown = members.filter(match);
    if (!shown.length) return null;
    return (
      <div className="tw:mb-2">
        <div className="tw:px-1 tw:py-1 tw:text-[11px] tw:font-semibold tw:uppercase tw:tracking-wide tw:text-primary">{title}</div>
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
            <span className="schema-tree-label tw:truncate" title={m.name}>{m.title}</span>
            {m.type ? <span className="schema-tree-column-type tw:ml-auto">{m.type}</span> : null}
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
          options={[
            ...(cubes ?? []).filter((c) => c.kind !== 'source'),
            ...(cubes ?? []).filter((c) => c.kind === 'source'),
          ].map((c) => ({ value: c.name, label: c.title, group: c.kind === 'view' ? 'Views' : c.kind === 'source' ? 'Connections' : 'Cubes' }))}
          onChange={(name) => {
            setBrowse(name ?? null);
            // Another cube: the chart starts over with its fields.
            if (chart && name !== chart.cube) onChange({ ...chart, cube: name ?? null, wells: {}, time: { ...chart.time, filter: null } });
          }}
        />
        {canEditSources || (source && !readOnly) ? (
          <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-1">
            {canEditSources ? (
              <Button size="xs" variant="outline" data-testid="add-source" onClick={() => setDialog('add')}>
                <Plus /> Connection source
              </Button>
            ) : null}
            {source && canEditSources ? (
              <Button size="icon-xs" variant="ghost" title={`Edit ${source.name}`} aria-label={`Edit ${source.name}`} data-testid="edit-source" onClick={() => setDialog('edit')}>
                <Pencil />
              </Button>
            ) : null}
            {source && !readOnly && onRemoveSource ? (
              (sourceUses?.(source.id) ?? 0) > 0 ? (
                <Confirm title={`${sourceUses!(source.id)} visual(s) use ${source.name}; they will be emptied.`} okText="Remove" onConfirm={remove}>
                  <Button size="icon-xs" variant="ghost" title={`Remove ${source.name}`} aria-label={`Remove ${source.name}`} data-testid="remove-source"><Trash2 /></Button>
                </Confirm>
              ) : (
                <Button size="icon-xs" variant="ghost" title={`Remove ${source.name}`} aria-label={`Remove ${source.name}`} data-testid="remove-source" onClick={remove}>
                  <Trash2 />
                </Button>
              )
            ) : null}
          </div>
        ) : null}
        <SearchInput value={search} onChange={setSearch} placeholder="Search fields" />
      </div>
      {dialog && basePath && workspaceId ? (
        <SourceDialog
          basePath={basePath}
          workspaceId={workspaceId}
          initial={dialog === 'edit' ? source ?? undefined : undefined}
          existing={sources}
          onClose={() => setDialog(null)}
          onSave={(saved) => {
            if (dialog === 'edit') onUpdateSource?.(saved);
            else {
              onAddSource?.(saved);
              const name = sourceCubeName(saved.id);
              setBrowse(name);
              // An empty visual starts on the new source.
              if (chart && !chartFields(chart).length) onChange({ ...chart, cube: name, wells: {}, time: { ...chart.time, filter: null } });
            }
            setDialog(null);
          }}
        />
      ) : null}
      <div className="tw:flex-1 tw:overflow-y-auto tw:p-2">
        {source ? (
          <SourceFields source={source} chart={chart} readOnly={readOnly} term={term} onChange={onChange} onUpdateSource={onUpdateSource} />
        ) : cube ? (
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
