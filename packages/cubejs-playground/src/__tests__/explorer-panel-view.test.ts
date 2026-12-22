// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from 'vitest';

import type { TreeItem } from '../pages/Explorer/folderTree';
import {
  DEFAULT_SORT, DEFAULT_VIEW, loadSort, loadView, nextSort, saveSort, saveView, sortItems, VIEW_MODES,
} from '../pages/Explorer/panelView';

const folder = (name: string, createdAt?: string): TreeItem => ({
  kind: 'folder',
  folder: {
    id: name, workspaceId: 'w', parentId: null, name, restricted: false, canWrite: true, canManage: false, createdAt, createdBy: 'ana',
  },
  children: [],
});
const dash = (name: string, updatedAt?: string, updatedBy?: string): TreeItem => ({
  kind: 'dashboard',
  dashboard: {
    id: name, workspaceId: 'w', folderId: null, name, version: 1, canWrite: true, updatedAt, updatedBy,
  },
});
const names = (items: TreeItem[]) => items.map((it) => (it.kind === 'folder' ? it.folder.name : it.dashboard.name));

describe('panel views', () => {
  afterEach(() => {
    window.localStorage.clear();
    vi.restoreAllMocks();
  });

  it('offers the file manager views', () => {
    expect(VIEW_MODES.map((m) => m.label)).toEqual([
      'Extra large icons', 'Large icons', 'Medium icons', 'Small icons', 'List', 'Details', 'Tiles', 'Content',
    ]);
  });

  it('remembers the view and the sort, and falls back to the defaults', () => {
    expect(loadView()).toBe(DEFAULT_VIEW);
    saveView('tiles');
    expect(loadView()).toBe('tiles');
    window.localStorage.setItem('cubePlayground.dashboardsView', 'bogus');
    expect(loadView()).toBe(DEFAULT_VIEW);
    expect(loadSort()).toEqual(DEFAULT_SORT);
    saveSort({ key: 'modified', desc: true });
    expect(loadSort()).toEqual({ key: 'modified', desc: true });
    window.localStorage.setItem('cubePlayground.dashboardsSort', '{nope');
    expect(loadSort()).toEqual(DEFAULT_SORT);
  });

  it('still works when storage throws', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => { throw new Error('blocked'); });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => { throw new Error('blocked'); });
    expect(() => saveView('list')).not.toThrow();
    expect(loadView()).toBe(DEFAULT_VIEW);
    expect(loadSort()).toEqual(DEFAULT_SORT);
  });

  it('flips a column on a second click, and sorts a new one ascending', () => {
    expect(nextSort({ key: 'name', desc: false }, 'name')).toEqual({ key: 'name', desc: true });
    expect(nextSort({ key: 'name', desc: true }, 'modified')).toEqual({ key: 'modified', desc: false });
  });

  it('sorts with folders always first', () => {
    const items = [dash('b', '2026-01-02', 'zoe'), folder('Z'), dash('a10', '2026-01-03', 'ana'), folder('a'), dash('a2', '2026-01-01')];
    expect(names(sortItems(items, { key: 'name', desc: false }))).toEqual(['a', 'Z', 'a2', 'a10', 'b']);
    expect(names(sortItems(items, { key: 'name', desc: true }))).toEqual(['Z', 'a', 'b', 'a10', 'a2']);
    expect(names(sortItems(items, { key: 'modified', desc: true }))).toEqual(['Z', 'a', 'a10', 'b', 'a2']);
    expect(names(sortItems(items, { key: 'modifiedBy', desc: false }))).toEqual(['a', 'Z', 'a2', 'a10', 'b']);
  });
});
