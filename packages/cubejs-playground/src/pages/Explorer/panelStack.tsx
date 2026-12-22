// A panel stack on the canvas (as in MicroStrategy): panels in the same place, one shown at a
// time, picked with tabs above (horizontal), a rail beside (vertical) or no selector at all.
// The visuals of the panel shown are laid out by the editor (`children`).

import { ReactNode } from 'react';
import {
  CalendarDays, ChartColumn, ChartGantt, Gauge, House, Layers, List, LucideIcon, Map as MapIcon, Server, Settings, Table,
} from 'lucide-react';

import { cn } from '@/lib/utils';

import type { ChartSpec, PanelSpec } from './dashboards';

export const PANEL_ICON: Record<PanelSpec['icon'], LucideIcon | null> = {
  none: null,
  map: MapIcon,
  gantt: ChartGantt,
  calendar: CalendarDays,
  server: Server,
  layers: Layers,
  chart: ChartColumn,
  table: Table,
  list: List,
  home: House,
  gauge: Gauge,
  settings: Settings,
};

/** The panel a stack shows: the viewer's pick, else its default, else its first. */
export function shownPanel(chart: ChartSpec, picked: string | undefined): string {
  const panels = chart.stack?.panels ?? [];
  if (picked && panels.some((p) => p.id === picked)) return picked;
  if (chart.stack && panels.some((p) => p.id === chart.stack!.active)) return chart.stack.active;
  return panels[0]?.id ?? '';
}

export function PanelStackView({
  chart, shown, onShow, children,
}: {
  chart: ChartSpec;
  shown: string;
  onShow: (panelId: string) => void;
  // The visuals of a panel.
  children: (panelId: string) => ReactNode;
}) {
  const stack = chart.stack;
  if (!stack) return null;
  const vertical = stack.selector === 'vertical';
  const tab = (p: PanelSpec) => {
    const Icon = PANEL_ICON[p.icon];
    const on = p.id === shown;
    return (
      <button
        key={p.id}
        type="button"
        role="tab"
        aria-selected={on}
        title={p.title}
        data-testid="stack-tab"
        onClick={(e) => {
          e.stopPropagation();
          onShow(p.id);
        }}
        className={cn(
          'tw:flex tw:cursor-pointer tw:items-center tw:border-0 tw:text-xs tw:font-medium tw:transition-colors',
          vertical
            ? 'tw:w-full tw:flex-col tw:gap-1 tw:rounded-lg tw:px-1.5 tw:py-2 tw:text-center'
            : 'tw:gap-1.5 tw:rounded-md tw:px-3 tw:py-1.5',
          on ? 'tw:bg-primary/10 tw:text-primary' : 'tw:bg-transparent tw:text-muted-foreground tw:hover:bg-accent tw:hover:text-foreground',
        )}
      >
        {Icon ? <Icon className={vertical ? 'tw:size-5' : 'tw:size-3.5'} /> : null}
        <span className={cn('tw:max-w-full tw:truncate', vertical && 'tw:text-[11px] tw:leading-tight')}>{p.title}</span>
      </button>
    );
  };
  const selector = stack.selector === 'none' ? null : (
    <div
      role="tablist"
      aria-orientation={vertical ? 'vertical' : 'horizontal'}
      aria-label={chart.title || 'Panels'}
      data-testid="stack-selector"
      className={cn(
        'tw:flex tw:flex-none tw:gap-1',
        vertical ? 'tw:w-20 tw:flex-col tw:overflow-y-auto tw:border-r tw:border-border tw:p-1.5' : 'tw:flex-wrap tw:border-b tw:border-border tw:px-2 tw:py-1.5',
      )}
    >
      {stack.panels.map(tab)}
    </div>
  );
  return (
    <div className={cn('tw:flex tw:h-full tw:min-h-0', vertical ? 'tw:flex-row' : 'tw:flex-col')} data-testid="panel-stack" data-selector={stack.selector}>
      {selector}
      <div className="panel-stack-body tw:relative tw:min-h-0 tw:min-w-0 tw:flex-1 tw:overflow-auto" role="tabpanel" data-panel={shown}>
        {children(shown)}
      </div>
    </div>
  );
}
