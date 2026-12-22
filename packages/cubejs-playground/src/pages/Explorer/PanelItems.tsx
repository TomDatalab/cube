// One level of a workspace in the Dashboards panel, drawn in the chosen view: icons (four sizes),
// list, details (sortable columns), tiles or content. Every view takes the same handlers for an
// item (open, context menu, keyboard, drag and drop), from `itemProps`.

import { ReactNode, useContext } from 'react';
import { ArrowDown, ArrowUp } from 'lucide-react';

import { cn } from '@/lib/utils';

import type { ChartSpec } from './dashboards';
import { DashboardThumbnail, FolderGlyph } from './fileIcons';
import { KindContext } from './objectKinds';
import type { TreeItem } from './folderTree';
import type { Sort, SortKey, ViewMode } from './panelView';

const when = (iso?: string) => (iso ? new Date(iso).toLocaleString('en-GB', { dateStyle: 'short', timeStyle: 'short' }) : '');

export const itemName = (it: TreeItem) => (it.kind === 'folder' ? it.folder.name : it.dashboard.name);
const itemType = (it: TreeItem, noun: string) => (it.kind === 'folder' ? 'Folder' : noun);
const itemWhen = (it: TreeItem) => when(it.kind === 'folder' ? it.folder.createdAt : it.dashboard.updatedAt);
const itemWho = (it: TreeItem) => (it.kind === 'folder' ? it.folder.createdBy : it.dashboard.updatedBy) ?? '';
const itemCount = (it: TreeItem) => {
  if (it.kind !== 'folder') return '';
  const n = it.children.length;
  return n === 1 ? '1 item' : `${n} items`;
};
/** The line under a name in tiles and content: what it is and its size or last change. */
const itemSummary = (it: TreeItem, noun: string) => {
  if (it.kind === 'folder') return `Folder · ${itemCount(it)}`;
  const d = it.dashboard;
  return d.updatedAt ? `${noun} · updated ${when(d.updatedAt)}${d.updatedBy ? ` by ${d.updatedBy}` : ''}` : noun;
};

// The icon of an item at a size (px), a lock on a restricted folder.
// A dashboard with its charts fetched shows its real thumbnail; until then, or when it cannot be
// read, the generic sheet.
function ItemIcon({ it, size, charts }: { it: TreeItem; size: number; charts?: ChartSpec[] | 'error' }) {
  const { Glyph } = useContext(KindContext);
  let icon;
  if (it.kind === 'folder') icon = <FolderGlyph size={size} restricted={it.folder.restricted} />;
  else if (charts && charts !== 'error') icon = <DashboardThumbnail charts={charts} size={size} />;
  else icon = <Glyph size={size} />;
  return <span className="tw:inline-flex tw:shrink-0" aria-hidden>{icon}</span>;
}

// The name, truncated; a restricted folder says so to screen readers.
function Name({ it, className }: { it: TreeItem; className?: string }) {
  return (
    <>
      <span className={cn('tw:truncate', className)}>{itemName(it)}</span>
      {it.kind === 'folder' && it.folder.restricted ? <span className="tw:sr-only"> (restricted access)</span> : null}
    </>
  );
}

const ICON_SIZES: Partial<Record<ViewMode, { icon: number; width: number }>> = {
  extraLarge: { icon: 112, width: 168 },
  large: { icon: 72, width: 120 },
  medium: { icon: 44, width: 96 },
};

const ITEM = 'tw:cursor-pointer tw:border-0 tw:bg-transparent tw:text-foreground tw:hover:bg-accent tw:focus-visible:outline-2 tw:focus-visible:outline-ring';

const COLUMNS: { key: SortKey; label: string; className?: string }[] = [
  { key: 'name', label: 'Name' },
  { key: 'modified', label: 'Date modified', className: 'tw:hidden tw:sm:block' },
  { key: 'type', label: 'Type', className: 'tw:hidden tw:md:block' },
  { key: 'modifiedBy', label: 'Modified by', className: 'tw:hidden tw:lg:block' },
];
const DETAILS_GRID = 'tw:grid tw:grid-cols-[minmax(0,1fr)] tw:sm:grid-cols-[minmax(0,1fr)_10rem] tw:md:grid-cols-[minmax(0,1fr)_10rem_7rem] tw:lg:grid-cols-[minmax(0,1fr)_10rem_7rem_10rem] tw:items-center tw:gap-3';

/** The views that show each dashboard's real thumbnail. */
export const THUMBNAIL_VIEWS: ViewMode[] = ['extraLarge', 'large', 'medium'];

export function PanelItems({
  items, mode, sort, onSort, itemProps, label, previews,
}: {
  items: TreeItem[];
  mode: ViewMode;
  sort: Sort;
  onSort: (key: SortKey) => void;
  // The element props of an item: handlers, data attributes and a className for its state.
  itemProps: (it: TreeItem) => Record<string, any> & { className?: string };
  label: string;
  // The charts of the dashboards whose thumbnails are fetched, by id.
  previews?: Map<string, ChartSpec[] | 'error'>;
}) {
  const { Noun } = useContext(KindContext);
  const key = (it: TreeItem) => (it.kind === 'folder' ? `f-${it.folder.id}` : `d-${it.dashboard.id}`);
  const button = (it: TreeItem, className: string, children: ReactNode) => {
    const { className: state, ...rest } = itemProps(it);
    return (
      <button type="button" key={key(it)} {...rest} className={cn(ITEM, className, state)} title={itemName(it)}>
        {children}
      </button>
    );
  };

  const big = ICON_SIZES[mode];
  if (big) {
    return (
      <div
        role="list"
        aria-label={label}
        data-view={mode}
        className="tw:grid tw:gap-2"
        style={{ gridTemplateColumns: `repeat(auto-fill, minmax(${big.width}px, 1fr))` }}
      >
        {items.map((it) => (
          <div role="listitem" key={key(it)}>
            {button(it, 'tw:flex tw:w-full tw:flex-col tw:items-center tw:gap-1.5 tw:rounded-md tw:p-2 tw:text-center tw:text-sm', (
              <>
                <ItemIcon it={it} size={big.icon} charts={it.kind === 'dashboard' ? previews?.get(it.dashboard.id) : undefined} />
                <Name it={it} className="tw:w-full" />
              </>
            ))}
          </div>
        ))}
      </div>
    );
  }

  if (mode === 'small' || mode === 'list') {
    // Small icons run across, the list runs down in columns.
    return (
      <div
        role="list"
        aria-label={label}
        data-view={mode}
        className={mode === 'small' ? 'tw:grid tw:gap-x-2 tw:gap-y-0.5' : 'tw:gap-x-4'}
        style={mode === 'small' ? { gridTemplateColumns: 'repeat(auto-fill, minmax(200px, 1fr))' } : { columnWidth: 220 }}
      >
        {items.map((it) => (
          <div role="listitem" key={key(it)} className="tw:break-inside-avoid">
            {button(it, 'tw:flex tw:w-full tw:items-center tw:gap-2 tw:rounded tw:px-2 tw:py-1 tw:text-left tw:text-sm', (
              <>
                <ItemIcon it={it} size={20} />
                <Name it={it} />
              </>
            ))}
          </div>
        ))}
      </div>
    );
  }

  if (mode === 'tiles') {
    return (
      <div
        role="list"
        aria-label={label}
        data-view={mode}
        className="tw:grid tw:gap-2"
        style={{ gridTemplateColumns: 'repeat(auto-fill, minmax(260px, 1fr))' }}
      >
        {items.map((it) => (
          <div role="listitem" key={key(it)}>
            {button(it, 'tw:flex tw:w-full tw:items-center tw:gap-3 tw:rounded-md tw:border tw:border-border tw:p-3 tw:text-left', (
              <>
                <ItemIcon it={it} size={40} />
                <span className="tw:flex tw:min-w-0 tw:flex-col">
                  <Name it={it} className="tw:text-sm tw:font-medium" />
                  <span className="tw:truncate tw:text-xs tw:text-muted-foreground">{itemSummary(it, Noun)}</span>
                </span>
              </>
            ))}
          </div>
        ))}
      </div>
    );
  }

  if (mode === 'content') {
    return (
      <ul aria-label={label} data-view={mode} className="tw:m-0 tw:list-none tw:divide-y tw:p-0">
        {items.map((it) => (
          <li key={key(it)}>
            {button(it, 'tw:flex tw:w-full tw:items-center tw:gap-4 tw:px-3 tw:py-3 tw:text-left', (
              <>
                <ItemIcon it={it} size={36} />
                <span className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col">
                  <Name it={it} className="tw:text-sm tw:font-medium" />
                  <span className="tw:text-xs tw:text-muted-foreground">{itemType(it, Noun)}</span>
                </span>
                <span className="tw:hidden tw:shrink-0 tw:flex-col tw:items-end tw:text-xs tw:text-muted-foreground tw:sm:flex">
                  <span>{it.kind === 'folder' ? itemCount(it) : (itemWhen(it) ? `Modified ${itemWhen(it)}` : '')}</span>
                  <span>{itemWho(it)}</span>
                </span>
              </>
            ))}
          </li>
        ))}
      </ul>
    );
  }

  // Details: a header of sortable columns over one row per item.
  return (
    <div role="table" aria-label={label} data-view="details" className="tw:rounded-md tw:border">
      <div role="row" className={cn(DETAILS_GRID, 'tw:border-b tw:px-3 tw:py-1.5 tw:text-xs tw:text-muted-foreground')}>
        {COLUMNS.map((c) => {
          const active = sort.key === c.key;
          return (
            <span
              role="columnheader"
              key={c.key}
              aria-sort={active ? (sort.desc ? 'descending' : 'ascending') : 'none'}
              className={c.className}
            >
              <button
                type="button"
                data-testid={`sort-${c.key}`}
                onClick={() => onSort(c.key)}
                className="tw:flex tw:cursor-pointer tw:items-center tw:gap-1 tw:border-0 tw:bg-transparent tw:p-0 tw:text-xs tw:text-muted-foreground tw:hover:text-foreground"
              >
                {c.label}
                {active ? (sort.desc ? <ArrowDown className="tw:size-3" /> : <ArrowUp className="tw:size-3" />) : null}
              </button>
            </span>
          );
        })}
      </div>
      <div role="rowgroup" className="tw:divide-y">
        {items.map((it) => (
          <div role="row" key={key(it)}>
            {button(it, cn(DETAILS_GRID, 'tw:w-full tw:px-3 tw:py-2 tw:text-left tw:text-sm'), (
              <>
                <span role="cell" className="tw:flex tw:min-w-0 tw:items-center tw:gap-2">
                  <ItemIcon it={it} size={20} />
                  <Name it={it} />
                </span>
                <span role="cell" className="tw:hidden tw:text-muted-foreground tw:sm:block">{itemWhen(it)}</span>
                <span role="cell" className="tw:hidden tw:text-muted-foreground tw:md:block">
                  {it.kind === 'folder' ? `Folder · ${itemCount(it)}` : 'Dashboard'}
                </span>
                <span role="cell" className="tw:hidden tw:text-muted-foreground tw:lg:block">{itemWho(it)}</span>
              </>
            ))}
          </div>
        ))}
      </div>
    </div>
  );
}
