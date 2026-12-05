// How the Dashboards panel lays out a level of a workspace, like the views of a file manager:
// icons in four sizes, a list, details (sortable columns), tiles and content.

import type { TreeItem } from './folderTree';

export type ViewMode = 'extraLarge' | 'large' | 'medium' | 'small' | 'list' | 'details' | 'tiles' | 'content';

export const VIEW_MODES: { mode: ViewMode; label: string }[] = [
  { mode: 'extraLarge', label: 'Extra large icons' },
  { mode: 'large', label: 'Large icons' },
  { mode: 'medium', label: 'Medium icons' },
  { mode: 'small', label: 'Small icons' },
  { mode: 'list', label: 'List' },
  { mode: 'details', label: 'Details' },
  { mode: 'tiles', label: 'Tiles' },
  { mode: 'content', label: 'Content' },
];

export const DEFAULT_VIEW: ViewMode = 'details';

export type SortKey = 'name' | 'modified' | 'modifiedBy' | 'type';
export type Sort = { key: SortKey; desc: boolean };
export const DEFAULT_SORT: Sort = { key: 'name', desc: false };

const VIEW_KEY = 'cubePlayground.dashboardsView';
const SORT_KEY = 'cubePlayground.dashboardsSort';

const isMode = (v: unknown): v is ViewMode => VIEW_MODES.some((m) => m.mode === v);
const SORT_KEYS: SortKey[] = ['name', 'modified', 'modifiedBy', 'type'];

/** The remembered view; the default when there is none or storage is unavailable. */
export function loadView(): ViewMode {
  try {
    const v = window.localStorage.getItem(VIEW_KEY);
    return isMode(v) ? v : DEFAULT_VIEW;
  } catch {
    return DEFAULT_VIEW;
  }
}

export function saveView(mode: ViewMode) {
  try {
    window.localStorage.setItem(VIEW_KEY, mode);
  } catch {
    // A convenience only.
  }
}

export function loadSort(): Sort {
  try {
    const v = JSON.parse(window.localStorage.getItem(SORT_KEY) || 'null');
    return v && SORT_KEYS.includes(v.key) && typeof v.desc === 'boolean' ? v : DEFAULT_SORT;
  } catch {
    return DEFAULT_SORT;
  }
}

export function saveSort(sort: Sort) {
  try {
    window.localStorage.setItem(SORT_KEY, JSON.stringify(sort));
  } catch {
    // A convenience only.
  }
}

/** Clicking a column: the same one flips its direction, another sorts ascending by it. */
export function nextSort(sort: Sort, key: SortKey): Sort {
  return sort.key === key ? { key, desc: !sort.desc } : { key, desc: false };
}

const nameOf = (it: TreeItem) => (it.kind === 'folder' ? it.folder.name : it.dashboard.name);
const modifiedOf = (it: TreeItem) => (it.kind === 'folder' ? it.folder.createdAt : it.dashboard.updatedAt) ?? '';
const modifiedByOf = (it: TreeItem) => (it.kind === 'folder' ? it.folder.createdBy : it.dashboard.updatedBy) ?? '';
const typeOf = (it: TreeItem) => (it.kind === 'folder' ? 'Folder' : 'Dashboard');

/** A level's items in the given order, folders always before dashboards (as a file manager does). */
export function sortItems(items: TreeItem[], sort: Sort): TreeItem[] {
  const text = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: 'base', numeric: true });
  const by: Record<SortKey, (a: TreeItem, b: TreeItem) => number> = {
    name: (a, b) => text(nameOf(a), nameOf(b)),
    modified: (a, b) => modifiedOf(a).localeCompare(modifiedOf(b)),
    modifiedBy: (a, b) => text(modifiedByOf(a), modifiedByOf(b)),
    type: (a, b) => text(typeOf(a), typeOf(b)),
  };
  const cmp = by[sort.key];
  return [...items].sort((a, b) => {
    if (a.kind !== b.kind) return a.kind === 'folder' ? -1 : 1;
    const c = cmp(a, b) || text(nameOf(a), nameOf(b));
    return sort.desc ? -c : c;
  });
}
