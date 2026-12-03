import { useEffect, useMemo, useRef, useState } from 'react';
import RGL, { Layout as GridItemLayout } from 'react-grid-layout';
import { Prompt, useHistory } from 'react-router-dom';
import {
  Copy, Database, FileDown, FileUp, GripVertical, LayoutDashboard, Link2, Maximize2, Minimize2, Save, Trash2,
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
  changeVisual, ChartSpec, Dashboard, DashboardSettings, defaultSettings, deleteDashboard, getDashboard, GRID_COLUMNS, newChart, newChartId,
  saveDashboard,
} from './dashboards';
import { useWorkspaceMeta } from './meta';
import {
  addField, DataPane, FIELD_DRAG, PaneTab, VISUAL_DRAG, VisualizationsPane,
} from './Panes';
import { Example } from './examples';
import { ElementView, readImage } from './elements';
import {
  dashboardXml, downloadXml, parseDashboardXml, readTextFile, xmlFileName,
} from './xml';
import {
  isElement, VISUAL_BY_ID, VISUAL_IDS, VisualId,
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
  const [dataOpen, setDataOpen] = useState(true);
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

  const { cubes, error: metaError } = useWorkspaceMeta(basePath, dashboard?.workspaceId ?? null);
  const look = useMemo(() => lookup(cubes), [cubes]);
  const readOnly = !dashboard?.canWrite;
  const layout = useMemo<GridItemLayout[]>(
    () => charts.map((c) => ({ i: c.id, ...c.layout, minW: 2, minH: 3 })),
    [charts]
  );
  const current = charts.find((c) => c.id === selected) ?? null;

  const change = (next: ChartSpec[]) => {
    setCharts(next);
    setDirty(true);
  };
  const updateChart = (chart: ChartSpec) => change(charts.map((c) => (c.id === chart.id ? chart : c)));
  const addChart = (visual: VisualId, at: { x?: number; y?: number } = {}) => {
    const chart = newChart(visual, at, charts);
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
  const addImage = async (file: File, at: { x?: number; y?: number }) => {
    try {
      const image = await readImage(file);
      const chart = newChart('image', at, charts);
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
    change(charts.filter((c) => c.id !== chartId));
    if (selected === chartId) setSelected(null);
    if (focus === chartId) setFocus(null);
  };
  const openEar = (chart: ChartSpec, ear: Ear) => {
    setSelected(chart.id);
    if (ear === 'data') setDataOpen(true);
    else setTab(ear);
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

  if (loadError) {
    return <div role="alert" className="tw:p-6 tw:text-sm tw:text-destructive" data-testid="editor-error">{loadError}</div>;
  }
  if (!dashboard) {
    return <EmptyState><Spinner className="tw:mx-auto" /></EmptyState>;
  }

  const card = (chart: ChartSpec) => {
    const isSelected = chart.id === selected;
    const spec = VISUAL_BY_ID[chart.visual];
    return (
      <div
        key={chart.id}
        data-testid={`chart-${chart.id}`}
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
          'dashboard-visual tw:group tw:relative tw:flex tw:h-full tw:flex-col tw:rounded-xl tw:border tw:bg-card tw:text-muted-foreground tw:transition-shadow',
          isSelected ? 'tw:border-primary tw:ring-2 tw:ring-primary/25' : 'tw:border-border/70 tw:hover:border-border'
        )}
      >
        <div className="tw:flex tw:min-h-8 tw:items-center tw:gap-1.5 tw:px-3 tw:pt-2">
          {readOnly ? null : (
            <span className="chart-drag tw:-ml-1 tw:cursor-move tw:text-muted-foreground/40 tw:opacity-0 tw:transition-opacity tw:group-hover:opacity-100" title="Drag to move" aria-label="Move visual">
              <GripVertical className="tw:size-4" />
            </span>
          )}
          {chart.format.showTitle ? (
            <span className="tw:truncate tw:text-sm tw:font-semibold tw:text-foreground">{chart.title || spec.label}</span>
          ) : null}
          <div className="tw:absolute tw:right-2 tw:top-1.5 tw:z-[3] tw:flex tw:items-center tw:gap-0.5 tw:rounded-md tw:border tw:border-border tw:bg-card tw:p-0.5 tw:opacity-0 tw:shadow-sm tw:transition-opacity tw:group-hover:opacity-100 tw:focus-within:opacity-100">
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
        </div>
        <div className="tw:min-h-0 tw:flex-1 tw:px-2 tw:pb-2">
          {isElement(chart.visual)
            ? <ElementView chart={chart} readOnly={readOnly} onChange={updateChart} onError={(m) => notify.error(m)} />
            : <ChartView basePath={basePath} workspaceId={dashboard.workspaceId} chart={chart} cubes={cubes} syncId={settings.sync ? `dash-${dashboard.id}` : undefined} />}
        </div>
        {readOnly ? null : (
          <EarTabs
            open={isSelected ? (dataOpen ? 'data' : tab) : null}
            onOpen={(ear) => openEar(chart, ear)}
            className={cn('tw:absolute tw:-right-[25px] tw:top-10 tw:z-10 tw:transition-opacity', isSelected ? 'tw:opacity-100' : 'tw:opacity-0 tw:group-hover:opacity-100')}
          />
        )}
      </div>
    );
  };

  const focused = charts.find((c) => c.id === focus);

  return (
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
        <div className="dashboard-canvas tw:relative tw:min-w-0 tw:flex-1 tw:overflow-auto tw:p-3" onClick={() => setSelected(null)}>
          {focused ? (
            <div className="tw:h-[calc(100vh-170px)] tw:min-h-80">{card(focused)}</div>
          ) : (
            <>
              {!charts.length ? (
                <EmptyState className="tw:pointer-events-none tw:absolute tw:inset-x-0 tw:top-24">
                  {readOnly ? 'This dashboard has no visuals yet.' : 'Drag a visual from the Visualizations pane onto the canvas.'}
                </EmptyState>
              ) : null}
              <Grid
                className="dashboard-grid tw:min-h-[70vh]"
                layout={layout}
                cols={GRID_COLUMNS}
                rowHeight={ROW_HEIGHT}
                margin={[12, 12]}
                isDraggable={!readOnly}
                isResizable={!readOnly}
                isDroppable={!readOnly}
                droppingItem={{ i: '__dropping__', w: 6, h: 8 }}
                draggableHandle=".chart-drag"
                compactType="vertical"
                onDropDragOver={(e) => {
                  // Only visuals and image files land on the grid; fields go into a visual.
                  if (e.dataTransfer?.types.includes(FIELD_DRAG)) return false;
                  if (e.dataTransfer?.types.includes('Files')) return VISUAL_BY_ID.image.size;
                  const v = (window as any).__dashboardDragType as VisualId | undefined;
                  return v && VISUAL_BY_ID[v] ? VISUAL_BY_ID[v].size : undefined;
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
                  const file = event.dataTransfer?.files?.[0];
                  if (file) {
                    addImage(file, item ? { x: item.x, y: item.y } : {});
                    return;
                  }
                  const visual = (event.dataTransfer?.getData(VISUAL_DRAG) || (window as any).__dashboardDragType) as VisualId;
                  (window as any).__dashboardDragType = undefined;
                  if (VISUAL_IDS.includes(visual)) addChart(visual, item ? { x: item.x, y: item.y } : {});
                }}
              >
                {charts.map(card)}
              </Grid>
            </>
          )}
        </div>

        {readOnly ? null : (
          <>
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
            />
            {dataOpen ? (
              <DataPane cubes={cubes} error={metaError} chart={current} readOnly={readOnly} onChange={updateChart} onClose={() => setDataOpen(false)} />
            ) : null}
          </>
        )}
      </div>
    </div>
  );
}
