import { ReactNode, useState } from 'react';
import {
  CalendarClock, ChevronDown, Database, GalleryVerticalEnd, GripVertical, LayoutGrid, Paintbrush, Sigma, Type, Wrench, X,
} from 'lucide-react';

import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Switch } from '@/components/ui/switch';
import { EmptyState, Field, SearchInput, SimpleSelect } from '@/components/kit';
import { cn } from '@/lib/utils';

import { DASHBOARD_PALETTES } from '../../QueryBuilderV2/utils/chart-colors';
import { Example, EXAMPLE_COUNT, EXAMPLES } from './examples';
import { Thumb } from './thumbs';
import { readImage } from './elements';
import {
  ALIGNS, BAR_SHAPES, ChartSpec, chartFields, changeVisual, CURVES, DATE_RANGES, DateRange, defaultElement, EASINGS,
  EFFECT_SPEEDS, FILLS, Granularity, GRANULARITIES, IMAGE_FITS, TEXT_EFFECTS, LEGEND_ICONS, LEGEND_POSITIONS, LegendPosition, MemberKind, PIE_LABELS,
  TEXT_SIZES, TONES, TREND_STYLES,
} from './dashboards';
import { CubeMeta, Member } from './meta';
import {
  isElement, PALETTE_IDS, PaletteId, VISUALS, VISUAL_BY_ID, VisualId, WellId, WellSpec,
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

function Section({ title, children, defaultOpen = true }: { title: string; children: ReactNode; defaultOpen?: boolean }) {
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
};

/** Power BI's Visualizations pane: the visual types, then Build or Format for the selected one. */
export function VisualizationsPane({
  chart, readOnly, tab, onTab, onAdd, onExample, onChange, kindOf, titleOf, cubes,
}: VisualsProps) {
  const [over, setOver] = useState<WellId | null>(null);
  const [gallery, setGallery] = useState<'visuals' | 'examples'>('visuals');
  const spec = chart ? VISUAL_BY_ID[chart.visual] : null;
  const cube = cubes?.find((c) => c.name === chart?.cube);
  const timeFields = chart ? chartFields(chart).filter((f) => kindOf(f) === 'time') : [];

  return (
    <section className="tw:flex tw:w-[272px] tw:flex-none tw:flex-col tw:border-l tw:border-border tw:bg-card" aria-label="Visualizations" data-testid="pane-visualizations">
      <PaneHeader icon={<Paintbrush />} title="Visualizations" />
      <div className="tw:flex tw:gap-1 tw:border-b tw:border-border tw:px-2 tw:pt-2" role="tablist" aria-label="Pick from">
        {(['visuals', 'examples'] as const).map((g) => (
          <button
            key={g}
            type="button"
            role="tab"
            aria-selected={gallery === g}
            aria-label={g === 'visuals' ? 'Visuals' : `Examples (${EXAMPLE_COUNT})`}
            title={g === 'visuals' ? 'Visuals' : `Recharts examples (${EXAMPLE_COUNT})`}
            data-testid={`gallery-${g}`}
            onClick={() => setGallery(g)}
            className={cn(
              'tw:-mb-px tw:cursor-pointer tw:rounded-t-md tw:border tw:px-2.5 tw:py-1 tw:text-xs tw:font-medium',
              gallery === g ? 'tw:border-border tw:border-b-card tw:bg-card tw:text-primary' : 'tw:border-transparent tw:text-foreground/70 tw:hover:text-primary'
            )}
          >
            {g === 'visuals' ? <LayoutGrid className="tw:size-4" /> : <GalleryVerticalEnd className="tw:size-4" />}
          </button>
        ))}
      </div>
      {gallery === 'examples' ? <ExampleList readOnly={readOnly} onPick={onExample} hasChart={Boolean(chart)} /> : null}
      <div className={cn('tw:grid tw:grid-cols-6 tw:gap-1 tw:border-b tw:border-border tw:p-2', gallery === 'examples' && 'tw:hidden')} role="listbox" aria-label="Visual types">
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
              <EmptyState className="tw:px-4">{chart.visual === 'text' ? 'A text box has no data: write in it (double-click) and style it in Format.' : 'An image has no data: choose it and fit it in Format.'}</EmptyState>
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
            ) : null}
            {tab === 'format' ? <FormatPane chart={chart} readOnly={readOnly} onChange={onChange} /> : null}
          </div>
        </>
      )}
    </section>
  );
}

/** The recharts example gallery as icons, by the examples page's categories. */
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

/** A text box's or an image's Format. */
function ElementFormat({ chart, readOnly, onChange }: { chart: ChartSpec; readOnly: boolean; onChange: (c: ChartSpec) => void }) {
  const e = chart.element ?? defaultElement();
  const set = (patch: Partial<typeof e>) => onChange({ ...chart, element: { ...e, ...patch } });
  const [error, setError] = useState<string | null>(null);
  const off = readOnly;
  if (chart.visual === 'text') {
    return (
      <>
        <Section title="Text">
          <textarea
            aria-label="Text"
            value={e.text}
            disabled={off}
            onChange={(ev) => set({ text: ev.target.value })}
            rows={4}
            className="tw:w-full tw:rounded-md tw:border tw:border-input tw:bg-transparent tw:px-2 tw:py-1 tw:text-sm"
            data-testid="element-text-input"
          />
          <Choice label="Size" value={e.fontSize} disabled={off} options={TEXT_SIZES.map((x) => [x, `${x}px`] as const)} onChange={(x) => set({ fontSize: x })} />
          <Toggle label="Bold" checked={e.bold} disabled={off} onChange={(x) => set({ bold: x })} />
          <Toggle label="Italic" checked={e.italic} disabled={off} onChange={(x) => set({ italic: x })} />
          <Choice label="Align" value={e.align} disabled={off} options={ALIGNS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ align: x })} />
          <Choice label="Vertical" value={e.valign} disabled={off} options={[['top', 'Top'], ['middle', 'Middle'], ['bottom', 'Bottom']] as const} onChange={(x) => set({ valign: x })} />
          <Choice label="Color" value={e.tone} disabled={off} options={TONES.map((x) => [x, { foreground: 'Text', muted: 'Subtle', primary: 'Accent' }[x]] as const)} onChange={(x) => set({ tone: x })} />
          <Toggle label="Background" checked={e.background} disabled={off} onChange={(x) => set({ background: x })} />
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

function FormatPane({ chart, readOnly, onChange }: { chart: ChartSpec; readOnly: boolean; onChange: (c: ChartSpec) => void }) {
  if (isElement(chart.visual)) return <ElementFormat chart={chart} readOnly={readOnly} onChange={onChange} />;
  const f = chart.format;
  const v = chart.visual;
  const set = (patch: Partial<ChartSpec['format']>) => onChange({ ...chart, format: { ...f, ...patch } });
  const off = readOnly;
  return (
    <>
      <Section title="Title">
        <Toggle label="Show title" checked={f.showTitle} disabled={off} onChange={(x) => set({ showTitle: x })} />
        <Input aria-label="Title text" value={chart.title} disabled={off} onChange={(e) => onChange({ ...chart, title: e.target.value })} className="tw:mt-1 tw:h-8" />
      </Section>
      <Section title="Legend and tooltip">
        <Choice label="Legend" value={f.legend} disabled={off} options={LEGEND_POSITIONS.map((p) => [p, p === 'none' ? 'Hidden' : p[0].toUpperCase() + p.slice(1)] as const)} onChange={(x) => set({ legend: x as LegendPosition })} />
        <Choice label="Legend icon" value={f.legendIcon} disabled={off || f.legend === 'none'} options={LEGEND_ICONS.map((p) => [p, p[0].toUpperCase() + p.slice(1)] as const)} onChange={(x) => set({ legendIcon: x })} />
        <Choice label="Tooltip" value={f.tooltip} disabled={off} options={[['card', 'Card'], ['default', 'Simple'], ['none', 'Hidden']] as const} onChange={(x) => set({ tooltip: x })} />
      </Section>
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
        {SERIES.has(v) || PIES.has(v) || v === 'pyramid' || v === 'rangeArea' ? (
          <Choice label="Fill" value={f.fill} disabled={off} options={FILLS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ fill: x })} />
        ) : null}
      </Section>
      <Section title="Data labels">
        <Toggle label="Show values" checked={f.labels} disabled={off} onChange={(x) => set({ labels: x })} />
        {BARS.has(v) || LINES.has(v) ? <Toggle label="On a background" checked={f.labelBackground} disabled={off || !f.labels} onChange={(x) => set({ labelBackground: x })} /> : null}
        {PIES.has(v) || v === 'pie' ? (
          <Choice label="Slice labels" value={f.pieLabel} disabled={off} options={PIE_LABELS.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ pieLabel: x })} />
        ) : null}
      </Section>
      {CARTESIAN.has(v) ? (
        <Section title="Axes">
          <Toggle label="Gridlines" checked={f.grid} disabled={off} onChange={(x) => set({ grid: x })} />
          <Toggle label="Axis titles" checked={f.axisTitles} disabled={off} onChange={(x) => set({ axisTitles: x })} />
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
          {typeof f.xInterval === 'string' ? (
            <NumberField label="Min label gap" value={f.minTickGap} min={0} placeholder="16" disabled={off} onChange={(x) => set({ minTickGap: x ?? 0 })} />
          ) : null}
          <Choice label="X angle" value={f.xAngle} disabled={off} options={[[0, 'Straight'], [-45, 'Tilted']] as const} onChange={(x) => set({ xAngle: x })} />
          <NumberField label="Value min" value={f.yMin} disabled={off} onChange={(x) => set({ yMin: x })} />
          <NumberField label="Value max" value={f.yMax} disabled={off} onChange={(x) => set({ yMax: x })} />
          {SERIES.has(v) && v !== 'combo' ? <Toggle label="Second axis (last series)" checked={f.biaxial} disabled={off} onChange={(x) => set({ biaxial: x })} /> : null}
          {VERTICAL.has(v) ? <Toggle label="Vertical layout" checked={f.vertical} disabled={off} onChange={(x) => set({ vertical: x })} /> : null}
        </Section>
      ) : null}
      {LINES.has(v) ? (
        <Section title="Lines">
          <Choice label="Curve" value={f.curve} disabled={off} options={CURVES.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ curve: x })} />
          <Choice label="Markers" value={f.dots} disabled={off} options={[['none', 'None'], ['dot', 'Dots'], ['ring', 'Rings']] as const} onChange={(x) => set({ dots: x })} />
          <Toggle label="Dashed" checked={f.dashed} disabled={off} onChange={(x) => set({ dashed: x })} />
          <Toggle label="Connect gaps" checked={f.connectNulls} disabled={off} onChange={(x) => set({ connectNulls: x })} />
          {v === 'area' ? <Toggle label="Color by sign" checked={f.fillByValue} disabled={off} onChange={(x) => set({ fillByValue: x })} /> : null}
          {v === 'combo' ? <Choice label="Line values as" value={f.comboLine} disabled={off} options={[['line', 'Line'], ['area', 'Area']] as const} onChange={(x) => set({ comboLine: x })} /> : null}
        </Section>
      ) : null}
      {BARS.has(v) ? (
        <Section title="Bars">
          <Choice label="Shape" value={f.barShape} disabled={off} options={BAR_SHAPES.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ barShape: x })} />
          <Toggle label="Background" checked={f.barBackground} disabled={off} onChange={(x) => set({ barBackground: x })} />
          <NumberField label="Minimum height" value={f.minBarHeight} min={0} placeholder="0" disabled={off} onChange={(x) => set({ minBarHeight: x ?? 0 })} />
          {STACKED.has(v) ? <Toggle label="Stack by sign" checked={f.stackBySign} disabled={off} onChange={(x) => set({ stackBySign: x })} /> : null}
        </Section>
      ) : null}
      {CARTESIAN.has(v) ? (
        <Section title="Analytics">
          <Choice label="Reference line" value={f.reference} disabled={off} options={[['none', 'None'], ['average', 'Average'], ['max', 'Maximum'], ['min', 'Minimum'], ['zero', 'Zero'], ['value', 'Target']] as const} onChange={(x) => set({ reference: x })} />
          {f.reference === 'value' ? <NumberField label="Target" value={f.referenceValue} disabled={off} onChange={(x) => set({ referenceValue: x })} placeholder="Value" /> : null}
          {SERIES.has(v) || v === 'scatter' || v === 'bubble' ? <Toggle label="Trend line" checked={f.trendLine} disabled={off} onChange={(x) => set({ trendLine: x })} /> : null}
          {v === 'scatter' || v === 'bubble' ? <Toggle label="Join the points" checked={f.jointLine} disabled={off} onChange={(x) => set({ jointLine: x })} /> : null}
          {v !== 'scatter' && v !== 'bubble' ? <Toggle label="Zoom (drag on the chart)" checked={f.zoom} disabled={off} onChange={(x) => set({ zoom: x })} /> : null}
          {v !== 'scatter' && v !== 'bubble' ? <Toggle label="Brush (range slider)" checked={f.brush} disabled={off} onChange={(x) => set({ brush: x })} /> : null}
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
      {v === 'card' ? (
        <Section title="Trend">
          <Choice label="Tiny chart" value={f.trendStyle} disabled={off} options={TREND_STYLES.map((x) => [x, x[0].toUpperCase() + x.slice(1)] as const)} onChange={(x) => set({ trendStyle: x })} />
          <p className="tw:text-xs tw:text-muted-foreground">Put a field in Trend axis to draw it.</p>
        </Section>
      ) : null}
      <Section title="Animation">
        <Toggle label="Animate" checked={f.animate} disabled={off} onChange={(x) => set({ animate: x })} testid="format-animate" />
        <Choice label="Speed" value={f.duration} disabled={off || !f.animate} options={[['fast', 'Fast'], ['normal', 'Normal'], ['slow', 'Slow']] as const} onChange={(x) => set({ duration: x })} />
        <Choice label="Easing" value={f.easing} disabled={off || !f.animate} options={EASINGS.map((x) => [x, x] as const)} onChange={(x) => set({ easing: x })} />
        <Toggle label="When scrolled into view" checked={f.animateOnScroll} disabled={off || !f.animate} onChange={(x) => set({ animateOnScroll: x })} />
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
