import { useEffect, useMemo, useRef, useState } from 'react';
import RGL, { Layout as GridItemLayout } from 'react-grid-layout';
import { Prompt, useHistory } from 'react-router-dom';
import {
  Copy, Database, Expand, Layers, FileDown, ListFilter, FileUp, GripVertical, LayoutDashboard, Link2, Maximize2, Minimize2, Paintbrush, Save, Shrink, Trash2,
} from 'lucide-react';
import 'react-grid-layout/css/styles.css';
import 'react-resizable/css/styles.css';
import './grid.css';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Confirm, EmptyState, notify, Spinner, Tag } from '@/components/kit';
import { cn } from '@/lib/utils';

import { lookup, ChartView } from './ChartView';
import { Ear, EarTabs } from './ChartEars';
import {
  changeVisual, chartFields, chartsIn, ChartSpec, Dashboard, DashboardSettings, defaultSettings, deleteDashboard, getDashboard, GRID_COLUMNS, newChart, newChartId,
  ParentRef, removeWithChildren, saveDashboard, topCharts, cardLook, gridBehavior, CanvasLayout, fitRowHeight, layoutRows,
} from './dashboards';
import { PanelStackView, shownPanel } from './panelStack';
import { useWorkspaceMeta } from './meta';
import {
  addField, CHART_DRAG, DataPane, FIELD_DRAG, PaneTab, VISUAL_DRAG, VisualizationsPane,
} from './Panes';
import { Example } from './examples';
import { ElementView, readImage } from './elements';
import { SlicerView } from './slicers';
import { FilterProvider } from './filterContext';
import { SourcesProvider } from './sourceLoad';
import {
  parseMember, Source, sourceCubeName, sourceCubes, sourceMeasureKey,
} from './sources';
import {
  dashboardXml, downloadXml, parseDashboardXml, readTextFile, xmlFileName,
} from './xml';
import {
  isElement, isFilter, VISUAL_BY_ID, VISUAL_IDS, VisualId,
} from './visuals';

const Grid = RGL.WidthProvider(RGL);
export const ROW_HEIGHT = 32;

/** The charts with the grid's positions, or the same array when nothing moved. */
export function applyLayout(charts: ChartSpec[], layout: GridItemLayout[]): ChartSpec[] {
  const at = new Map(layout.map((l) => [l.i, l]));
  let changed = false;
  const next = charts.map((c) => {
    const l = at.get(c.id);
    if (!l || (l.x === c.layout.x && l.y === c.layout.y && l.w === c.layout.w && l.h === c.layout.h)) {
      return c;
    }
    changed = true;
    return { ...c, layout: { x: l.x, y: l.y, w: l.w, h: l.h } };
  });
  return changed ? next : charts;
}

type Props = {
  basePath: string;
  id: string;
  // After a delete: back to the list.
  onDeleted?: () => void;
  // After a save or a rename: the tree refreshes.
  onSaved?: (d: Pick<Dashboard, 'id' | 'workspaceId' | 'name'>) => void;
};

export function DashboardEditor({
  basePath, id, onDeleted, onSaved,
}: Props) {
  const history = useHistory();
  const [dashboard, setDashboard] = useState<Dashboard | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [warning, setWarning] = useState<string | null>(null);
  const [charts, setCharts] = useState<ChartSpec[]>([]);
  const [settings, setSettings] = useState<DashboardSettings>(defaultSettings);
  const [name, setName] = useState('');
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [tab, setTab] = useState<PaneTab>('build');
  // A dashboard opens with its panes closed: the toolbar buttons, or a
  // chart's ears, open them.
  const [dataOpen, setDataOpen] = useState(false);
  const [vizOpen, setVizOpen] = useState(false);
  const scrollEnd = useRef<number>();
  const [focus, setFocus] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  // The grid's first layout after opening only compacts what was saved: not a change.
  const settled = useRef(false);

  useEffect(() => {
    let live = true;
    setDashboard(null);
    setLoadError(null);
    getDashboard(basePath, id).then(
      ({ dashboard: d, warning: w }) => {
        if (!live) return;
        settled.current = false;
        setDashboard(d);
        setCharts(d.charts);
        setSettings(d.settings ?? defaultSettings());
        setName(d.name);
        setWarning(w ?? null);
        setDirty(false);
        setConflict(false);
        setSelected(null);
        setFocus(null);
      },
      (e) => live && setLoadError(e?.message || 'Could not open the dashboard')
    );
    return () => {
      live = false;
    };
  }, [basePath, id, reload]);

  // Leaving the page (a reload, closing the tab) with changes asks first.
  useEffect(() => {
    if (!dirty) return undefined;
    const ask = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', ask);
    return () => window.removeEventListener('beforeunload', ask);
  }, [dirty]);

  const { cubes: modelCubes, error: metaError } = useWorkspaceMeta(basePath, dashboard?.workspaceId ?? null);
  // The workspace's cubes and the dashboard's connection sources, as cubes too.
  // Rebuilt only when the sources or their measures in use change: a new array
  // reloads every visual.
  const measureKey = sourceMeasureKey(charts);
  const cubes = useMemo(
    () => (modelCubes === null && !metaError
      ? null
      : [...(modelCubes ?? []), ...sourceCubes(settings.sources, measureKey ? measureKey.split(',') : [])]),
    [modelCubes, metaError, settings.sources, measureKey],
  );
  const look = useMemo(() => lookup(cubes), [cubes]);
  // The whole dashboard on the screen: the browser's full screen of the canvas, or, when the
  // browser does not allow it, the canvas over the whole page. Nothing is edited meanwhile.
  const [presenting, setPresenting] = useState<null | 'screen' | 'page'>(null);
  const canvasRef = useRef<HTMLDivElement>(null);
  const [canvasHeight, setCanvasHeight] = useState(0);
  const readOnly = !dashboard?.canWrite || presenting !== null;
  // The canvas lays out its own visuals; those in a stack's panels are laid out in the panel.
  const top = useMemo(() => topCharts(charts), [charts]);
  const layout = useMemo<GridItemLayout[]>(
    () => top.map((c) => ({ i: c.id, ...c.layout, minW: 2, minH: 3 })),
    [top]
  );
  // The panel each stack shows, as the viewer picked it (not saved: the stack's default is).
  const [shown, setShown] = useState<Record<string, string>>({});
  const current = charts.find((c) => c.id === selected) ?? null;

  const change = (next: ChartSpec[]) => {
    setCharts(next);
    setDirty(true);
  };
  const updateChart = (chart: ChartSpec) => change(charts.map((c) => (c.id === chart.id ? chart : c)));
  // The dashboard's connection sources.
  const setSources = (sources: Source[]) => {
    setSettings((s) => ({ ...s, sources }));
    setDirty(true);
  };
  const usesSource = (c: ChartSpec, id: string) => c.cube === sourceCubeName(id)
    || chartFields(c).some((f) => parseMember(f)?.sourceId === id);
  const sourceUses = (id: string) => charts.filter((c) => usesSource(c, id)).length;
  const removeSource = (id: string) => {
    setSources(settings.sources.filter((x) => x.id !== id));
    // Its visuals start over, empty.
    if (sourceUses(id)) {
      change(charts.map((c) => (usesSource(c, id) ? { ...c, cube: null, wells: {}, time: { ...c.time, filter: null } } : c)));
    }
  };
  const addChart = (visual: VisualId, at: { x?: number; y?: number } = {}, parent?: ParentRef) => {
    const chart = newChart(visual, at, charts);
    if (parent) chart.parent = parent;
    // A new visual starts on the cube the others use.
    chart.cube = charts.find((c) => c.cube)?.cube ?? null;
    change([...charts, chart]);
    setSelected(chart.id);
    setTab(isElement(visual) ? 'format' : 'build');
  };
  // An example from the gallery: the selected visual becomes it, keeping the
  // fields it can, or it lands on the canvas as a new one.
  const applyExample = (example: Example) => {
    if (current) {
      const next = changeVisual(current, example.visual);
      updateChart({ ...next, title: example.name, format: { ...next.format, ...example.format } });
    } else {
      const chart = newChart(example.visual, {}, charts);
      chart.cube = charts.find((c) => c.cube)?.cube ?? null;
      chart.title = example.name;
      chart.format = { ...chart.format, ...example.format };
      change([...charts, chart]);
      setSelected(chart.id);
      setTab('build');
    }
    if (example.hint) notify.info(example.hint);
  };
  // A logo dropped from the desktop: an image element where it fell.
  const addImage = async (file: File, at: { x?: number; y?: number }, parent?: ParentRef) => {
    try {
      const image = await readImage(file);
      const chart = newChart('image', at, charts);
      if (parent) chart.parent = parent;
      chart.title = file.name;
      chart.element = { ...chart.element!, image, alt: file.name.replace(/\.[^.]+$/, '') };
      change([...charts, chart]);
      setSelected(chart.id);
      setTab('format');
    } catch (e: any) {
      notify.error(e.message);
    }
  };
  const importInput = useRef<HTMLInputElement>(null);
  // An exported XML in place of this dashboard's visuals; saved with Save.
  const importXml = async (file: File) => {
    try {
      const parsed = parseDashboardXml(await readTextFile(file));
      settled.current = false;
      change(parsed.charts);
      setSettings(parsed.settings);
      setSelected(null);
      notify.success(`Imported ${parsed.charts.length} visual(s) — Save to keep them`);
      parsed.warnings.forEach((w) => notify.info(w));
    } catch (e: any) {
      notify.error(e?.message || 'Could not import the file');
    } finally {
      if (importInput.current) importInput.current.value = '';
    }
  };
  const exportXml = () => {
    if (!dashboard) return;
    downloadXml(dashboardXml({
      name: name || dashboard.name, workspaceId: dashboard.workspaceId, charts, settings,
    }), xmlFileName(name || dashboard.name));
  };
  const duplicate = (chart: ChartSpec) => {
    const copy = { ...chart, id: newChartId(charts), title: `${chart.title} (copy)`, layout: { ...chart.layout, y: chart.layout.y + chart.layout.h } };
    change([...charts, copy]);
    setSelected(copy.id);
  };
  const removeChart = (chartId: string) => {
    // Out of the filters that applied to it, too; a stack goes with the visuals in its panels.
    const next = removeWithChildren(charts, chartId);
    change(next);
    if (selected && !next.some((c) => c.id === selected)) setSelected(null);
    if (focus === chartId) setFocus(null);
  };
  const openEar = (chart: ChartSpec, ear: Ear) => {
    setSelected(chart.id);
    if (ear === 'data') setDataOpen(true);
    else {
      setTab(ear);
      setVizOpen(true);
    }
  };

  async function save() {
    if (!dashboard || !name.trim()) return;
    setSaving(true);
    try {
      const result = await saveDashboard(basePath, {
        id: dashboard.id, name, version: dashboard.version, charts, settings,
      });
      if ('ok' in result) {
        setDashboard({
          ...dashboard, name: name.trim(), version: result.version, charts, settings,
        });
        setDirty(false);
        notify.success('Dashboard saved');
        onSaved?.({ id: dashboard.id, workspaceId: dashboard.workspaceId, name: name.trim() });
      } else if ('conflict' in result) {
        setConflict(true);
      } else {
        notify.error(result.error);
      }
    } finally {
      setSaving(false);
    }
  }

  async function remove() {
    if (!dashboard) return;
    try {
      await deleteDashboard(basePath, dashboard.id);
      setDirty(false);
      notify.success('Dashboard deleted');
      if (onDeleted) onDeleted();
      else history.push('/explorer/dashboards');
    } catch (e: any) {
      notify.error(e?.message || 'Could not delete the dashboard');
    }
  }

  // The visual on the whole screen (the browser's full screen), if one is.
  const [fullId, setFullId] = useState<string | null>(null);
  useEffect(() => {
    const sync = () => setFullId((document.fullscreenElement as HTMLElement | null)?.dataset.chartId ?? null);
    document.addEventListener('fullscreenchange', sync);
    return () => document.removeEventListener('fullscreenchange', sync);
  }, []);
  useEffect(() => {
    const sync = () => {
      if (document.fullscreenElement && document.fullscreenElement === canvasRef.current) setPresenting('screen');
      else setPresenting((p) => (p === 'screen' ? null : p));
    };
    document.addEventListener('fullscreenchange', sync);
    return () => document.removeEventListener('fullscreenchange', sync);
  }, []);
  useEffect(() => {
    if (presenting !== 'page') return undefined;
    const esc = (e: KeyboardEvent) => { if (e.key === 'Escape') setPresenting(null); };
    document.addEventListener('keydown', esc);
    return () => document.removeEventListener('keydown', esc);
  }, [presenting]);
  // While presenting, the rows grow to fill the screen's height.
  useEffect(() => {
    const el = canvasRef.current;
    if (!presenting || !el) return undefined;
    const measure = () => setCanvasHeight(el.clientHeight);
    measure();
    const watch = typeof ResizeObserver !== 'undefined' ? new ResizeObserver(measure) : null;
    watch?.observe(el);
    return () => watch?.disconnect();
  }, [presenting]);
  const present = () => {
    setSelected(null);
    const el = canvasRef.current;
    if (el?.requestFullscreen && document.fullscreenEnabled !== false) {
      el.requestFullscreen().catch(() => setPresenting('page'));
    } else {
      setPresenting('page');
    }
  };
  const stopPresenting = () => {
    if (presenting === 'screen' && document.fullscreenElement) document.exitFullscreen?.().catch(() => {});
    setPresenting(null);
  };
  const toggleFullscreen = (el: HTMLElement | null) => {
    if (document.fullscreenElement) document.exitFullscreen?.().catch(() => {});
    else el?.requestFullscreen?.().catch(() => notify.error('The browser did not allow full screen.'));
  };
  const canFullscreen = typeof document !== 'undefined' && document.fullscreenEnabled;

  if (loadError) {
    return <div role="alert" className="tw:p-6 tw:text-sm tw:text-destructive" data-testid="editor-error">{loadError}</div>;
  }
  if (!dashboard) {
    return <EmptyState><Spinner className="tw:mx-auto" /></EmptyState>;
  }

  // Dragging a visual onto a filter's "Applies to": its picture follows the pointer; the grid
  // ignores the drag (onDropDragOver), so nothing moves.
  const hasFilters = charts.some((c) => isFilter(c.visual));
  const selectedFilter = charts.find((c) => c.id === selected && isFilter(c.visual));
  const startLink = (e: React.DragEvent, chart: ChartSpec) => {
    e.stopPropagation();
    (window as any).__dashboardDragType = undefined;
    e.dataTransfer.setData(CHART_DRAG, chart.id);
    e.dataTransfer.setData('text/plain', chart.title);
    e.dataTransfer.effectAllowed = 'link';
    const cardEl = (e.currentTarget as HTMLElement).closest('.dashboard-visual');
    if (cardEl) e.dataTransfer.setDragImage(cardEl, 24, 16);
    // "Applies to" is in the filter's Build tab: show it for the drop.
    if (selectedFilter) {
      setVizOpen(true);
      setTab('build');
    }
  };

  // Where a visual or an image file dropped on a grid lands: on the canvas, or in a panel.
  const dropOnGrid = (item: GridItemLayout | undefined, event: DragEvent, parent?: ParentRef) => {
    if (event.dataTransfer?.types.includes(CHART_DRAG)) return;
    const at = item ? { x: item.x, y: item.y } : {};
    const file = event.dataTransfer?.files?.[0];
    if (file) {
      addImage(file, at, parent);
      return;
    }
    const visual = (event.dataTransfer?.getData(VISUAL_DRAG) || (window as any).__dashboardDragType) as VisualId;
    (window as any).__dashboardDragType = undefined;
    if (VISUAL_IDS.includes(visual)) addChart(visual, at, parent);
  };
  const dragSize = (e: DragEvent) => {
    // Only visuals and image files land on the grid; fields go into a visual.
    if (e.dataTransfer?.types.includes(FIELD_DRAG)) return false;
    // A visual on its way to a filter: no room opens, nothing moves.
    if (e.dataTransfer?.types.includes(CHART_DRAG)) return false;
    if (e.dataTransfer?.types.includes('Files')) return VISUAL_BY_ID.image.size;
    const v = (window as any).__dashboardDragType as VisualId | undefined;
    return v && VISUAL_BY_ID[v] ? VISUAL_BY_ID[v].size : undefined;
  };
  const inStack = (e: Event) => Boolean((e.target as Element | null)?.closest?.('.panel-stack-body'));
  // The layout of the canvas a visual is on: its panel's, else the dashboard's.
  const canvasLayout = (chart: ChartSpec): CanvasLayout => {
    if (chart.parent) {
      const stack = charts.find((c) => c.id === chart.parent!.stack);
      const panel = stack?.stack?.panels.find((p) => p.id === chart.parent!.panel);
      if (panel) return panel.layout ?? 'grid';
    }
    return settings.layout ?? 'grid';
  };

  // The visuals of one panel of a stack, on a grid of their own.
  const panelGrid = (stack: ChartSpec, panelId: string) => {
    const kids = chartsIn(charts, stack.id, panelId);
    const parent = { stack: stack.id, panel: panelId };
    const behavior = gridBehavior(stack.stack?.panels.find((p) => p.id === panelId)?.layout ?? 'grid');
    return (
      // A drop here is the panel's, not the canvas's too.
      <div className="tw:h-full" onDrop={(e) => e.stopPropagation()} data-testid="panel-grid">
        {!kids.length ? (
          <EmptyState className="tw:pointer-events-none tw:absolute tw:inset-x-0 tw:top-10 tw:text-xs">
            {readOnly ? 'This panel has no visuals yet.' : 'Drag a visual from the Visualizations pane into this panel.'}
          </EmptyState>
        ) : null}
        <Grid
          key={panelId}
          className="dashboard-grid panel-grid tw:min-h-full"
          layout={kids.map((c) => ({ i: c.id, ...c.layout, minW: 2, minH: 3 }))}
          cols={GRID_COLUMNS}
          rowHeight={rowHeight}
          margin={[10, 10]}
          isDraggable={!readOnly}
          isResizable={!readOnly}
          isDroppable={!readOnly}
          droppingItem={{ i: '__dropping__', w: 6, h: 8 }}
          draggableHandle=".chart-drag-in"
          compactType={behavior.compactType}
          allowOverlap={behavior.allowOverlap}
          onDropDragOver={(e) => {
            // A stack inside a stack takes the drop in its own panel.
            if ((e.target as Element | null)?.closest?.('.panel-stack-body') !== (e.currentTarget as Element | null)?.closest?.('.panel-stack-body')) return false;
            return dragSize(e as unknown as DragEvent);
          }}
          onLayoutChange={(next) => {
            const placed = applyLayout(charts, next.filter((l) => l.i !== '__dropping__'));
            if (placed !== charts) change(placed);
          }}
          onDrop={(_layout, item, event) => dropOnGrid(item, event as DragEvent, parent)}
        >
          {kids.map((c) => card(c, true))}
        </Grid>
      </div>
    );
  };

  const card = (chart: ChartSpec, nested = false) => {
    const isSelected = chart.id === selected;
    const linkable = !readOnly && hasFilters && !isFilter(chart.visual) && !isElement(chart.visual);
    const isTarget = Boolean(selectedFilter?.slicer?.targets.includes(chart.id));
    const spec = VISUAL_BY_ID[chart.visual];
    const looks = cardLook(chart.format, canvasLayout(chart) === 'free');
    // No card and no title: the visual fills its whole box; the editing controls float over it.
    const bleed = looks.background === 'none' && !chart.format.showTitle;
    // With no title on a card that is not solid, the header row takes no room: it floats.
    const floating = !chart.format.showTitle && looks.background !== 'solid';
    return (
      <div
        key={chart.id}
        data-testid={`chart-${chart.id}`}
        data-chart-id={chart.id}
        data-card={looks.background}
        style={looks.zIndex !== undefined ? { zIndex: looks.zIndex } : undefined}
        onClick={(e) => {
          e.stopPropagation();
          setSelected(chart.id);
        }}
        onDragOver={(e) => {
          if (!readOnly && e.dataTransfer.types.includes(FIELD_DRAG)) e.preventDefault();
        }}
        onDrop={(e) => {
          const field = e.dataTransfer.getData(FIELD_DRAG);
          if (!field) return;
          e.preventDefault();
          e.stopPropagation();
          updateChart(addField(chart, field, look.kind(field)));
          setSelected(chart.id);
        }}
        className={cn(
          'dashboard-visual tw:group tw:relative tw:flex tw:h-full tw:flex-col tw:rounded-xl tw:border tw:text-muted-foreground tw:transition-shadow',
          // Its card: solid, see-through over what lies under it (e.g. a map), or none.
          looks.background === 'solid' && 'tw:bg-card',
          looks.background === 'translucent' && 'tw:bg-card/85 tw:shadow-lg tw:backdrop-blur-md',
          looks.background === 'none' && 'tw:bg-transparent',
          isSelected ? 'tw:border-primary tw:ring-2 tw:ring-primary/25'
            : looks.background === 'none' ? 'tw:border-transparent tw:hover:border-border/70' : 'tw:border-border/70 tw:hover:border-border',
          // The visuals the selected filter applies to.
          isTarget && 'tw:outline-2 tw:outline-offset-2 tw:outline-dashed tw:outline-primary/70'
        )}
        data-filter-target={isTarget || undefined}
      >
        <div className={cn('tw:flex tw:min-h-8 tw:items-center tw:gap-1.5 tw:px-3 tw:pt-2', floating && 'tw:absolute tw:inset-x-0 tw:top-0 tw:z-[4]')} data-testid="chart-header" data-floating={floating}>
          {readOnly ? null : (
            <span className={cn(nested ? 'chart-drag-in' : 'chart-drag', 'dashboard-chrome tw:-ml-1 tw:cursor-move tw:text-muted-foreground/40 tw:opacity-0 tw:transition-opacity tw:group-hover:opacity-100')} title="Drag to move" aria-label="Move visual">
              <GripVertical className="tw:size-4" />
            </span>
          )}
          {chart.format.showTitle ? (
            <span
              className={cn('tw:truncate tw:text-sm tw:font-semibold tw:text-foreground', linkable && 'tw:cursor-grab')}
              draggable={linkable}
              onDragStart={linkable ? (e) => startLink(e, chart) : undefined}
              title={linkable ? 'Drag onto a filter\'s "Applies to"' : undefined}
              data-testid="chart-title"
            >
              {chart.title || spec.label}
            </span>
          ) : null}
          {presenting ? null : (
          <div className="dashboard-chrome tw:absolute tw:right-2 tw:top-1.5 tw:z-[3] tw:flex tw:items-center tw:gap-0.5 tw:rounded-md tw:border tw:border-border tw:bg-card tw:p-0.5 tw:opacity-0 tw:shadow-sm tw:transition-opacity tw:group-hover:opacity-100 tw:focus-within:opacity-100">
            <button
              type="button"
              aria-label={focus === chart.id ? 'Back to the dashboard' : 'Focus mode'}
              title={focus === chart.id ? 'Back to the dashboard' : 'Focus mode'}
              onClick={(e) => {
                e.stopPropagation();
                setFocus(focus === chart.id ? null : chart.id);
              }}
              className="tw:cursor-pointer tw:rounded tw:p-1 tw:hover:bg-accent tw:hover:text-foreground"
            >
              {focus === chart.id ? <Minimize2 className="tw:size-3.5" /> : <Maximize2 className="tw:size-3.5" />}
            </button>
            {linkable ? (
              <span
                role="button"
                tabIndex={-1}
                draggable
                onDragStart={(e) => startLink(e, chart)}
                aria-label="Drag onto a filter's Applies to"
                title={'Drag onto a filter\'s "Applies to"'}
                data-testid="chart-link-filter"
                className="tw:cursor-grab tw:rounded tw:p-1 tw:hover:bg-accent tw:hover:text-foreground"
              >
                <ListFilter className="tw:size-3.5" />
              </span>
            ) : null}
            {/* Full screen: not for filters, whose menus open outside the card. */}
            {canFullscreen && !presenting && !isFilter(chart.visual) ? (
              <button
                type="button"
                aria-label={fullId === chart.id ? 'Exit full screen' : 'Full screen'}
                title={fullId === chart.id ? 'Exit full screen (Esc)' : 'Full screen'}
                data-testid="chart-fullscreen"
                onClick={(e) => {
                  e.stopPropagation();
                  toggleFullscreen((e.currentTarget as HTMLElement).closest('.dashboard-visual'));
                }}
                className="tw:cursor-pointer tw:rounded tw:p-1 tw:hover:bg-accent tw:hover:text-foreground"
              >
                {fullId === chart.id ? <Shrink className="tw:size-3.5" /> : <Expand className="tw:size-3.5" />}
              </button>
            ) : null}
            {readOnly ? null : (
              <>
                <button type="button" aria-label="Duplicate visual" title="Duplicate" onClick={(e) => { e.stopPropagation(); duplicate(chart); }} className="tw:cursor-pointer tw:rounded tw:p-1 tw:hover:bg-accent tw:hover:text-foreground">
                  <Copy className="tw:size-3.5" />
                </button>
                <button type="button" aria-label="Remove visual" title="Remove" onClick={(e) => { e.stopPropagation(); removeChart(chart.id); }} className="tw:cursor-pointer tw:rounded tw:p-1 tw:hover:bg-accent tw:hover:text-destructive">
                  <Trash2 className="tw:size-3.5" />
                </button>
              </>
            )}
          </div>
          )}
        </div>
        <div className={cn('tw:min-h-0 tw:flex-1', bleed ? 'tw:overflow-hidden tw:rounded-xl' : cn('tw:px-2 tw:pb-2', floating && 'tw:pt-2'))} data-testid="chart-body" data-bleed={bleed || undefined}>
          {isFilter(chart.visual) ? <SlicerView chart={chart} basePath={basePath} workspaceId={dashboard.workspaceId} cubes={cubes} /> : null}
          {chart.visual === 'panelStack' ? (
            <PanelStackView chart={chart} shown={shownPanel(chart, shown[chart.id])} onShow={(p) => setShown((m) => ({ ...m, [chart.id]: p }))}>
              {(panelId) => panelGrid(chart, panelId)}
            </PanelStackView>
          ) : null}
          {isFilter(chart.visual) || chart.visual === 'panelStack' ? null : isElement(chart.visual)
            ? <ElementView chart={chart} readOnly={readOnly} onChange={updateChart} onError={(m) => notify.error(m)} basePath={basePath} workspaceId={dashboard.workspaceId} cubes={cubes} />
            : (
              <ChartView
                basePath={basePath}
                workspaceId={dashboard.workspaceId}
                chart={chart}
                cubes={cubes}
                syncId={settings.sync ? `dash-${dashboard.id}` : undefined}
                onFormat={readOnly ? undefined : (patch) => updateChart({ ...chart, format: { ...chart.format, ...patch } })}
              />
            )}
        </div>
        {/* With a filter selected, the other visuals can be dragged whole onto its "Applies to"
            (a click still selects; the toolbar stays above). The grid ignores the drag. */}
        {linkable && selectedFilter ? (
          <div
            draggable
            onDragStart={(e) => startLink(e, chart)}
            title={isTarget ? 'This filter applies to it' : 'Drag onto the filter\'s "Applies to"'}
            data-testid="chart-link-overlay"
            className="tw:group/link tw:absolute tw:inset-0 tw:z-[2] tw:flex tw:cursor-grab tw:items-end tw:justify-center tw:rounded-xl tw:transition-colors tw:hover:bg-primary/5 tw:active:cursor-grabbing"
          >
            <span className="tw:mb-2 tw:rounded-md tw:border tw:border-border tw:bg-card/95 tw:px-2 tw:py-0.5 tw:text-[11px] tw:text-foreground tw:opacity-0 tw:shadow-sm tw:transition-opacity tw:group-hover/link:opacity-100">
              {isTarget ? 'In this filter' : 'Drag onto "Applies to"'}
            </span>
          </div>
        ) : null}
        {readOnly ? null : (
          <EarTabs
            open={isSelected ? (dataOpen ? 'data' : (vizOpen ? tab : null)) : null}
            onOpen={(ear) => openEar(chart, ear)}
            className={cn('tw:absolute tw:-right-[25px] tw:top-10 tw:z-10 tw:transition-opacity', isSelected ? 'tw:opacity-100' : 'dashboard-chrome tw:opacity-0 tw:group-hover:opacity-100')}
          />
        )}
      </div>
    );
  };

  const focused = charts.find((c) => c.id === focus);
  // 24px: the canvas's padding.
  const rowHeight = presenting && canvasHeight
    ? fitRowHeight(layoutRows(charts), canvasHeight - 24, 12, ROW_HEIGHT)
    : ROW_HEIGHT;

  return (
    <SourcesProvider basePath={basePath} workspaceId={dashboard.workspaceId} sources={settings.sources}>
    <FilterProvider charts={charts} basePath={basePath} workspaceId={dashboard.workspaceId} cubes={cubes}>
    <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col" data-testid="dashboard-editor">
      <Prompt when={dirty} message="This dashboard has changes that are not saved. Leave anyway?" />

      {/* The ribbon */}
      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2 tw:border-b tw:border-border tw:bg-card tw:px-4 tw:py-2">
        <LayoutDashboard className="tw:size-5 tw:text-primary" />
        <Input
          aria-label="Dashboard name"
          value={name}
          disabled={readOnly}
          onChange={(e) => {
            setName(e.target.value);
            setDirty(true);
          }}
          className="tw:h-8 tw:max-w-xs tw:border-transparent tw:bg-transparent tw:text-base tw:font-semibold tw:shadow-none tw:hover:border-border tw:focus-visible:border-border"
        />
        {readOnly ? <Tag title="Your role in this workspace reads dashboards only">Read only</Tag> : null}
        {dirty ? <span className="tw:text-xs tw:text-muted-foreground" data-testid="unsaved">Unsaved changes</span> : null}
        <div className="tw:ml-auto tw:flex tw:items-center tw:gap-2">
          <Button variant="outline" size="icon-sm" onClick={present} aria-label="Full screen" title="Show the whole dashboard on the screen (Esc leaves)" data-testid="dashboard-fullscreen">
            <Maximize2 />
          </Button>
          <Button variant="outline" size="icon-sm" onClick={exportXml} aria-label="Export as XML" title="Export as XML (images embedded)" data-testid="export-xml">
            <FileDown />
          </Button>
          {readOnly ? null : (
            <>
              <Confirm title="Replace this dashboard's visuals with those of an XML file? Nothing is saved until you click Save." okText="Choose file" onConfirm={() => importInput.current?.click()}>
                <Button variant="outline" size="icon-sm" aria-label="Import from XML" title="Import from XML" data-testid="import-xml">
                  <FileUp />
                </Button>
              </Confirm>
              <input
                ref={importInput}
                type="file"
                accept=".xml,application/xml,text/xml"
                className="tw:hidden"
                data-testid="import-xml-file"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  if (file) importXml(file);
                }}
              />
              <Button
                variant={settings.layout === 'free' ? 'secondary' : 'outline'}
                size="icon-sm"
                aria-pressed={settings.layout === 'free'}
                title="Free layout: visuals may lie over each other (e.g. filters over a map). Each panel of a stack has its own in Format."
                aria-label="Free layout"
                data-testid="free-layout"
                onClick={() => {
                  setSettings({ ...settings, layout: settings.layout === 'free' ? 'grid' : 'free' });
                  setDirty(true);
                }}
              >
                <Layers />
              </Button>
              <Button
                variant={settings.sync ? 'secondary' : 'outline'}
                size="icon-sm"
                aria-pressed={settings.sync}
                title="Hovering one chart shows the same point on the others (Synchronized charts)"
                aria-label="Sync tooltips"
                data-testid="sync-tooltips"
                onClick={() => {
                  setSettings({ ...settings, sync: !settings.sync });
                  setDirty(true);
                }}
              >
                <Link2 />
              </Button>
              <Button variant={vizOpen ? 'secondary' : 'outline'} size="icon-sm" onClick={() => setVizOpen(!vizOpen)} aria-pressed={vizOpen} aria-label="Visualizations pane" title="Visualizations pane">
                <Paintbrush />
              </Button>
              <Button variant={dataOpen ? 'secondary' : 'outline'} size="icon-sm" onClick={() => setDataOpen(!dataOpen)} aria-pressed={dataOpen} aria-label="Data pane" title="Data pane">
                <Database />
              </Button>
              <Confirm title={`Delete the dashboard "${dashboard.name}"?`} okText="Delete" onConfirm={remove}>
                <Button variant="outline" size="icon-sm" aria-label="Delete dashboard" title="Delete dashboard"><Trash2 /></Button>
              </Confirm>
              <Button size="icon-sm" onClick={save} disabled={saving || !dirty || !name.trim()} data-testid="save-dashboard" aria-label="Save" title="Save">
                {saving ? <Spinner className="tw:text-current" /> : <Save />}
              </Button>
            </>
          )}
        </div>
      </div>

      {warning ? <div className="tw:mx-4 tw:mt-3 tw:rounded-md tw:border tw:border-border tw:bg-muted tw:px-3 tw:py-2 tw:text-sm">{warning}</div> : null}
      {conflict ? (
        <div role="alert" data-testid="save-conflict" className="tw:mx-4 tw:mt-3 tw:flex tw:flex-wrap tw:items-center tw:gap-3 tw:rounded-md tw:border tw:border-destructive/40 tw:bg-destructive/10 tw:px-3 tw:py-2 tw:text-sm tw:text-destructive">
          Someone saved this dashboard after you opened it. Nothing was overwritten.
          <Button size="sm" variant="outline" onClick={() => setReload((n) => n + 1)}>Open their version</Button>
        </div>
      ) : null}

      <div className="tw:flex tw:min-h-0 tw:flex-1">
        {/* The canvas */}
        <div
          ref={canvasRef}
          data-presenting={presenting ?? undefined}
          className={cn(
            'dashboard-canvas tw:relative tw:min-w-0 tw:flex-1 tw:overflow-auto tw:p-3',
            presenting && 'tw:bg-background',
            presenting === 'page' && 'tw:fixed tw:inset-0 tw:z-50',
          )}
          onClick={() => setSelected(null)}
          // While it scrolls, the cards passing under the pointer keep their toolbars hidden.
          onScroll={(e) => {
            const el = e.currentTarget;
            el.dataset.scrolling = 'true';
            window.clearTimeout(scrollEnd.current);
            scrollEnd.current = window.setTimeout(() => { delete el.dataset.scrolling; }, 200);
          }}
        >
          {presenting ? (
            <Button
              variant="outline"
              size="icon-sm"
              onClick={(e) => { e.stopPropagation(); stopPresenting(); }}
              aria-label="Exit full screen"
              title="Exit full screen (Esc)"
              data-testid="dashboard-exit-fullscreen"
              className="tw:fixed tw:right-3 tw:top-3 tw:z-[60] tw:bg-card/80 tw:opacity-60 tw:shadow-md tw:backdrop-blur tw:transition-opacity tw:hover:opacity-100"
            >
              <Minimize2 />
            </Button>
          ) : null}
          {focused ? (
            <div className="tw:h-[calc(100vh-170px)] tw:min-h-80">{card(focused, Boolean(focused.parent))}</div>
          ) : (
            <>
              {!top.length ? (
                <EmptyState className="tw:pointer-events-none tw:absolute tw:inset-x-0 tw:top-24">
                  {readOnly ? 'This dashboard has no visuals yet.' : 'Drag a visual from the Visualizations pane onto the canvas.'}
                </EmptyState>
              ) : null}
              <Grid
                className="dashboard-grid tw:min-h-[70vh]"
                layout={layout}
                cols={GRID_COLUMNS}
                rowHeight={rowHeight}
                margin={[12, 12]}
                isDraggable={!readOnly}
                isResizable={!readOnly}
                isDroppable={!readOnly}
                droppingItem={{ i: '__dropping__', w: 6, h: 8 }}
                draggableHandle=".chart-drag"
                compactType={gridBehavior(settings.layout ?? 'grid').compactType}
                allowOverlap={gridBehavior(settings.layout ?? 'grid').allowOverlap}
                onDropDragOver={(e) => {
                  // Over a stack's panel: the panel's own grid takes it.
                  if (inStack(e as unknown as Event)) return false;
                  return dragSize(e as unknown as DragEvent);
                }}
                onLayoutChange={(next) => {
                  const placed = applyLayout(charts, next.filter((l) => l.i !== '__dropping__'));
                  if (!settled.current) {
                    settled.current = true;
                    if (placed !== charts) setCharts(placed);
                  } else if (placed !== charts) {
                    change(placed);
                  }
                }}
                onDrop={(_layout, item, event) => {
                  if (inStack(event as unknown as Event)) return;
                  dropOnGrid(item, event as DragEvent);
                }}
              >
                {top.map((c) => card(c))}
              </Grid>
            </>
          )}
        </div>

        {readOnly ? null : (
          <>
            {vizOpen ? (
            <VisualizationsPane
              chart={current}
              readOnly={readOnly}
              tab={tab}
              onTab={setTab}
              onAdd={(v) => addChart(v)}
              onExample={applyExample}
              onChange={updateChart}
              kindOf={look.kind}
              titleOf={look.title}
              cubes={cubes}
              charts={charts}
              onCharts={change}
              onClose={() => setVizOpen(false)}
            />
            ) : null}
            {dataOpen ? (
              <DataPane
                cubes={cubes}
                error={metaError}
                chart={current}
                readOnly={readOnly}
                onChange={updateChart}
                onClose={() => setDataOpen(false)}
                basePath={basePath}
                workspaceId={dashboard.workspaceId}
                sources={settings.sources}
                onAddSource={(source) => setSources([...settings.sources, source])}
                onUpdateSource={(source) => setSources(settings.sources.map((x) => (x.id === source.id ? source : x)))}
                onRemoveSource={removeSource}
                sourceUses={sourceUses}
              />
            ) : null}
          </>
        )}
      </div>
    </div>
    </FilterProvider>
    </SourcesProvider>
  );
}
