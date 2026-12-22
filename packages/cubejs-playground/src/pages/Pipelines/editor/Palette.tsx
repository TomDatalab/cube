// The left panel: every component offered in the pipeline's mode, by
// category, with a search. Drag one onto the canvas, or click to add it.

import { useMemo, useState } from 'react';

import { SearchInput } from '@/components/kit';

import { CATEGORIES, categoryColor, ComponentSpec, paletteFor } from '../catalog';
import type { PipelineKind, PipelineMode } from '../types';

export const DRAG_TYPE = 'application/x-pipeline-component';

export function Palette({
  mode, onAdd, kind = 'pipeline', self, customVersion = 0,
}: {
  mode: PipelineMode;
  onAdd: (type: string) => void;
  // `component`: editing a custom component (its inputs and outputs offered)
  kind?: PipelineKind;
  // the component being edited, left out of the list
  self?: string;
  // changes when the custom components were loaded again
  customVersion?: number;
}) {
  const [query, setQuery] = useState('');
  const offered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return paletteFor(mode, kind, self).filter((c) => !q || `${c.label} ${c.description} ${c.type}`.toLowerCase().includes(q));
  }, [mode, query, kind, self, customVersion]);

  const item = (c: ComponentSpec) => {
    const Icon = c.icon;
    const color = categoryColor(c.category);
    return (
      <li key={c.type}>
        <button
          type="button"
          draggable
          data-component={c.type}
          title={c.description}
          className="tw:flex tw:w-full tw:cursor-grab tw:items-center tw:gap-2 tw:rounded-md tw:border tw:border-transparent tw:bg-transparent tw:px-2 tw:py-1.5 tw:text-left tw:text-sm tw:text-foreground tw:hover:border-border tw:hover:bg-accent tw:active:cursor-grabbing"
          onDragStart={(e) => {
            e.dataTransfer.setData(DRAG_TYPE, c.type);
            e.dataTransfer.effectAllowed = 'copy';
          }}
          onClick={() => onAdd(c.type)}
        >
          <span className="tw:flex tw:size-7 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-md tw:border-2 tw:bg-card" style={{ borderColor: color }}>
            <Icon className="tw:size-3.5" style={{ color }} />
          </span>
          <span className="tw:min-w-0">
            <span className="tw:block tw:truncate">{c.label}</span>
          </span>
        </button>
      </li>
    );
  };

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col" data-testid="pipeline-palette">
      <div className="tw:p-3">
        <SearchInput value={query} onChange={setQuery} placeholder="Search components" />
      </div>
      <div className="tw:min-h-0 tw:flex-1 tw:overflow-y-auto tw:px-2 tw:pb-3">
        {CATEGORIES.map((cat) => {
          const items = offered.filter((c) => c.category === cat.id);
          if (!items.length) {
            return null;
          }
          return (
            <section key={cat.id} className="tw:mb-3" aria-label={cat.label}>
              <h3 className="tw:mx-2 tw:mb-1 tw:flex tw:items-center tw:gap-2 tw:text-xs tw:font-semibold tw:tracking-wide tw:text-muted-foreground tw:uppercase">
                <span className="tw:size-2 tw:rounded-full" style={{ background: cat.color }} />
                {cat.label}
              </h3>
              <ul className="tw:m-0 tw:list-none tw:p-0">{items.map(item)}</ul>
            </section>
          );
        })}
        {!offered.length ? <p className="tw:px-2 tw:text-sm tw:text-muted-foreground">No component matches.</p> : null}
      </div>
    </div>
  );
}
