import { useEffect, useMemo, useRef, useState } from 'react';
import RGL, { Layout as GridItemLayout } from 'react-grid-layout';
import { Prompt, useHistory } from 'react-router-dom';
import {
  AreaChartOutlined, BarChartOutlined, DeleteOutlined, DragOutlined, LineChartOutlined, NumberOutlined,
  PieChartOutlined, TableOutlined,
} from '@ant-design/icons';
import 'react-grid-layout/css/styles.css';
import 'react-resizable/css/styles.css';
import './grid.css';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Confirm, EmptyState, notify, Spinner, Tag } from '@/components/kit';
import { cn } from '@/lib/utils';

import { ChartView } from './ChartView';
import { EarPanel, EarTabs, Ear } from './ChartEars';
import {
  CHART_LABELS, CHART_TYPES, ChartSpec, ChartType, Dashboard, deleteDashboard, getDashboard, GRID_COLUMNS,
  newChart, saveDashboard,
} from './dashboards';
import { useWorkspaceMeta } from './meta';

const Grid = RGL.WidthProvider(RGL);
export const ROW_HEIGHT = 32;
const DRAG_TYPE = 'application/x-dashboard-chart';

const ICONS: Record<ChartType, JSX.Element> = {
  bar: <BarChartOutlined />,
  line: <LineChartOutlined />,
  area: <AreaChartOutlined />,
  pie: <PieChartOutlined />,
  kpi: <NumberOutlined />,
  table: <TableOutlined />,
};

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

export function DashboardEditor({ basePath, id, onDeleted, onSaved }: Props) {
  const history = useHistory();
  const [dashboard, setDashboard] = useState<Dashboard | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [warning, setWarning] = useState<string | null>(null);
  const [charts, setCharts] = useState<ChartSpec[]>([]);
  const [name, setName] = useState('');
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [ear, setEar] = useState<Ear | null>(null);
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
        setName(d.name);
        setWarning(w ?? null);
        setDirty(false);
        setConflict(false);
        setSelected(null);
        setEar(null);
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
  const addChart = (type: ChartType, at: { x?: number; y?: number; w?: number; h?: number } = {}) => {
    const chart = newChart(type, at, charts);
    change([...charts, chart]);
    setSelected(chart.id);
    setEar('cube');
  };
  const removeChart = (chartId: string) => {
    change(charts.filter((c) => c.id !== chartId));
    if (selected === chartId) {
      setSelected(null);
      setEar(null);
    }
  };

  async function save() {
    if (!dashboard || !name.trim()) return;
    setSaving(true);
    try {
      const result = await saveDashboard(basePath, { id: dashboard.id, name, version: dashboard.version, charts });
      if ('ok' in result) {
        setDashboard({ ...dashboard, name: name.trim(), version: result.version, charts });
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

  return (
    <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col" data-testid="dashboard-editor">
      <Prompt when={dirty} message="This dashboard has changes that are not saved. Leave anyway?" />

      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2 tw:border-b tw:border-border tw:px-4 tw:py-3">
        <Input
          aria-label="Dashboard name"
          value={name}
          disabled={readOnly}
          onChange={(e) => {
            setName(e.target.value);
            setDirty(true);
          }}
          className="tw:h-9 tw:max-w-sm tw:text-base tw:font-semibold"
        />
        {readOnly ? <Tag title="Your role in this workspace reads dashboards only">Read only</Tag> : null}
        {dirty ? <span className="tw:text-xs tw:text-muted-foreground" data-testid="unsaved">Unsaved changes</span> : null}
        <div className="tw:ml-auto tw:flex tw:gap-2">
          {readOnly ? null : (
            <>
              <Confirm title={`Delete the dashboard "${dashboard.name}"?`} okText="Delete" onConfirm={remove}>
                <Button variant="outline" size="sm"><DeleteOutlined /> Delete</Button>
              </Confirm>
              <Button size="sm" onClick={save} disabled={saving || !dirty || !name.trim()} data-testid="save-dashboard">
                {saving ? <Spinner className="tw:text-current" /> : null}
                Save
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
        {readOnly ? null : (
          <aside className="tw:w-36 tw:flex-none tw:border-r tw:border-border tw:p-3" aria-label="Charts">
            <div className="tw:mb-2 tw:text-xs tw:font-medium tw:uppercase tw:text-muted-foreground">Charts</div>
            <div className="tw:flex tw:flex-col tw:gap-1.5">
              {CHART_TYPES.map((type) => (
                <button
                  key={type}
                  type="button"
                  draggable
                  // react-grid-layout needs some data to accept the drop.
                  onDragStart={(e) => {
                    e.dataTransfer.setData(DRAG_TYPE, type);
                    e.dataTransfer.setData('text/plain', type);
                    (window as any).__dashboardDragType = type;
                  }}
                  onClick={() => addChart(type)}
                  title={`Drag onto the dashboard, or click to add a ${CHART_LABELS[type].toLowerCase()} chart`}
                  data-testid={`palette-${type}`}
                  className="tw:flex tw:cursor-grab tw:items-center tw:gap-2 tw:rounded-md tw:border tw:border-border tw:bg-card tw:px-2 tw:py-1.5 tw:text-sm tw:hover:border-primary tw:active:cursor-grabbing"
                >
                  {ICONS[type]}
                  {CHART_LABELS[type]}
                </button>
              ))}
            </div>
          </aside>
        )}

        <div className="tw:relative tw:min-w-0 tw:flex-1 tw:overflow-auto tw:p-2" onClick={() => { setSelected(null); setEar(null); }}>
          {!charts.length ? (
            <EmptyState className="tw:pointer-events-none tw:absolute tw:inset-x-0 tw:top-16">
              {readOnly ? 'This dashboard has no charts yet.' : 'Drag a chart type from the left onto the dashboard.'}
            </EmptyState>
          ) : null}
          <Grid
            className="dashboard-grid tw:min-h-[60vh]"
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
              const type = (event.dataTransfer?.getData(DRAG_TYPE) || (window as any).__dashboardDragType) as ChartType;
              (window as any).__dashboardDragType = undefined;
              if (CHART_TYPES.includes(type)) {
                addChart(type, item ? { x: item.x, y: item.y } : {});
              }
            }}
          >
            {charts.map((chart) => {
              const isSelected = chart.id === selected;
              return (
                <div
                  key={chart.id}
                  data-testid={`chart-${chart.id}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    setSelected(chart.id);
                  }}
                  className={cn(
                    'tw:group tw:relative tw:flex tw:flex-col tw:rounded-lg tw:border tw:bg-card tw:text-muted-foreground tw:shadow-sm',
                    isSelected ? 'tw:border-primary tw:ring-2 tw:ring-primary/30' : 'tw:border-border'
                  )}
                >
                  <div className="tw:flex tw:items-center tw:gap-2 tw:border-b tw:border-border/60 tw:px-3 tw:py-1.5">
                    {readOnly ? null : (
                      <span className="chart-drag tw:cursor-move tw:text-muted-foreground" title="Drag to move" aria-label="Move chart">
                        <DragOutlined />
                      </span>
                    )}
                    <span className="tw:truncate tw:text-sm tw:font-medium tw:text-foreground">{chart.title || CHART_LABELS[chart.type]}</span>
                    {readOnly ? null : (
                      <button
                        type="button"
                        aria-label="Remove chart"
                        title="Remove chart"
                        onClick={(e) => {
                          e.stopPropagation();
                          removeChart(chart.id);
                        }}
                        className="tw:ml-auto tw:cursor-pointer tw:rounded tw:p-1 tw:text-muted-foreground tw:opacity-0 tw:group-hover:opacity-100 tw:hover:text-destructive tw:focus-visible:opacity-100"
                      >
                        <DeleteOutlined />
                      </button>
                    )}
                  </div>
                  <div className="tw:min-h-0 tw:flex-1 tw:p-2">
                    <ChartView basePath={basePath} workspaceId={dashboard.workspaceId} chart={chart} cubes={cubes} />
                  </div>
                  {/* The ears: on the right edge, shown on hover and while the chart is selected. */}
                  <EarTabs
                    open={isSelected ? ear : null}
                    onOpen={(next) => {
                      setSelected(chart.id);
                      setEar(isSelected && ear === next ? null : next);
                    }}
                    className={cn(
                      'tw:absolute tw:-right-[26px] tw:top-8 tw:z-10',
                      isSelected ? 'tw:opacity-100' : 'tw:opacity-0 tw:group-hover:opacity-100'
                    )}
                  />
                </div>
              );
            })}
          </Grid>
        </div>

        {current && ear ? (
          <aside
            className="tw:w-72 tw:flex-none tw:overflow-y-auto tw:border-l tw:border-border tw:bg-card tw:p-4"
            aria-label="Chart settings"
            onClick={(e) => e.stopPropagation()}
          >
            <EarPanel ear={ear} chart={current} cubes={cubes} metaError={metaError} readOnly={readOnly} onChange={updateChart} />
          </aside>
        ) : null}
      </div>
    </div>
  );
}
