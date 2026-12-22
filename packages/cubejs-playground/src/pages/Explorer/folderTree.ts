// A workspace's folders and dashboards as a tree, and what the context menu
// of each row offers. Pure: the page draws it, the tests check it. The server
// decides every action; these only hide what the caller's permissions
// (`canWrite`, `canManage`) say it cannot do.

import type { DashboardSummary, Folder } from './dashboards';

export type FolderNode = { kind: 'folder'; folder: Folder; children: TreeItem[] };
export type DashboardLeaf = { kind: 'dashboard'; dashboard: DashboardSummary };
export type TreeItem = FolderNode | DashboardLeaf;

const byName = (a: { name: string }, b: { name: string }) => (
  a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }) || a.name.localeCompare(b.name)
);

/**
 * Folders (alphabetical) then the dashboards (alphabetical) at each level.
 * A folder whose parent the caller cannot read (not in `folders`), and a
 * dashboard whose folder is not listed, show at the top level.
 */
export function buildFolderTree(folders: Folder[], dashboards: DashboardSummary[]): TreeItem[] {
  const nodes = new Map<string, FolderNode>();
  folders.forEach((f) => nodes.set(f.id, { kind: 'folder', folder: f, children: [] }));

  const top: FolderNode[] = [];
  const childFolders = new Map<string, FolderNode[]>();
  nodes.forEach((n) => {
    const parent = n.folder.parentId;
    if (parent && parent !== n.folder.id && nodes.has(parent)) {
      childFolders.set(parent, [...(childFolders.get(parent) ?? []), n]);
    } else {
      top.push(n);
    }
  });

  // Folders the roots never reach sit in a parent cycle: they go to the top too.
  const reached = new Set<string>();
  const walk = (n: FolderNode) => {
    if (reached.has(n.folder.id)) return;
    reached.add(n.folder.id);
    (childFolders.get(n.folder.id) ?? []).forEach(walk);
  };
  top.forEach(walk);
  nodes.forEach((n) => {
    if (!reached.has(n.folder.id)) {
      top.push(n);
      walk(n);
    }
  });

  const leaves = new Map<string | null, DashboardLeaf[]>();
  dashboards.forEach((d) => {
    const at = d.folderId && nodes.has(d.folderId) ? d.folderId : null;
    leaves.set(at, [...(leaves.get(at) ?? []), { kind: 'dashboard', dashboard: d }]);
  });

  const placed = new Set<string>();
  const level = (folderNodes: FolderNode[], at: string | null): TreeItem[] => {
    const subs = folderNodes
      .filter((n) => !placed.has(n.folder.id))
      .sort((a, b) => byName(a.folder, b.folder));
    subs.forEach((n) => placed.add(n.folder.id));
    subs.forEach((n) => {
      n.children = level(childFolders.get(n.folder.id) ?? [], n.folder.id);
    });
    const ds = (leaves.get(at) ?? []).sort((a, b) => byName(a.dashboard, b.dashboard));
    return [...subs, ...ds];
  };
  return level(top, null);
}

/** Each readable folder's path from the top of the tree, e.g. "Sales / EU". */
type Named = Pick<Folder, 'id' | 'name' | 'parentId'>;

export function folderPaths(folders: Named[]): Map<string, string> {
  const byId = new Map(folders.map((f) => [f.id, f]));
  const paths = new Map<string, string>();
  folders.forEach((f) => {
    const names: string[] = [];
    const seen = new Set<string>();
    let at: Named | undefined = f;
    while (at && !seen.has(at.id)) {
      seen.add(at.id);
      names.unshift(at.name);
      at = at.parentId ? byId.get(at.parentId) : undefined;
    }
    paths.set(f.id, names.join(' / '));
  });
  return paths;
}

export type MoveTarget = { folderId: string | null; label: string };

/**
 * Where a dashboard can move: the root (with `write_objects` on the
 * workspace) and every folder the caller writes, but not where it is now.
 */
export function moveTargets(folders: Folder[], dashboard: DashboardSummary, canWriteRoot: boolean): MoveTarget[] {
  const paths = folderPaths(folders);
  const targets: MoveTarget[] = folders
    .filter((f) => f.canWrite && f.id !== dashboard.folderId)
    .map((f) => ({ folderId: f.id, label: paths.get(f.id) ?? f.name }))
    .sort((a, b) => a.label.localeCompare(b.label, undefined, { sensitivity: 'base' }));
  return canWriteRoot && dashboard.folderId ? [{ folderId: null, label: 'Workspace root' }, ...targets] : targets;
}

/** Whether `dashboard` can be dropped into `folderId` (null = the workspace's root): the caller writes
 * the dashboard and the destination, and it is not already there. The server checks it again. */
export function canDropDashboard(
  dashboard: DashboardSummary, folderId: string | null, folders: Folder[], canWriteRoot: boolean,
): boolean {
  if (!dashboard.canWrite || (dashboard.folderId ?? null) === folderId) return false;
  if (folderId == null) return canWriteRoot;
  return Boolean(folders.find((f) => f.id === folderId)?.canWrite);
}

/** One level of the tree: the root's (`folderId` null, or a folder no longer there) or a folder's. */
export function levelOf(tree: TreeItem[], folderId: string | null): TreeItem[] {
  if (folderId == null) return tree;
  const find = (items: TreeItem[]): TreeItem[] | null => {
    for (const it of items) {
      if (it.kind === 'folder') {
        if (it.folder.id === folderId) return it.children;
        const inner = find(it.children);
        if (inner) return inner;
      }
    }
    return null;
  };
  return find(tree) ?? tree;
}

/** The folders from the root down to `folderId`, over the ones the caller reads. */
export function folderTrail(folders: Folder[], folderId: string | null): Folder[] {
  const byId = new Map(folders.map((f) => [f.id, f]));
  const trail: Folder[] = [];
  const seen = new Set<string>();
  let at = folderId ? byId.get(folderId) : undefined;
  while (at && !seen.has(at.id)) {
    seen.add(at.id);
    trail.unshift(at);
    at = at.parentId ? byId.get(at.parentId) : undefined;
  }
  return trail;
}

// ---- Context menus ----

export type MenuAction =
  | 'newDashboard' | 'newFolder' | 'import'
  | 'newDashboardHere' | 'newSubfolder' | 'rename' | 'restrict' | 'unrestrict' | 'access' | 'deleteFolder'
  | 'open' | 'move';

export type MenuItem = { action: MenuAction; label: string; disabled?: boolean; hint?: string; destructive?: boolean };

/** The workspace's menu: all need `write_objects` on the workspace (`canWrite` of the listing). */
export function workspaceMenu(canWrite: boolean): MenuItem[] {
  if (!canWrite) return [];
  return [
    { action: 'newDashboard', label: 'New dashboard' },
    { action: 'newFolder', label: 'New folder' },
    { action: 'import', label: 'Import XML…' },
  ];
}

/** A folder's menu: `write` creates in it and renames it; `manage` restricts it, edits its access, deletes it. */
export function folderMenu(f: Pick<Folder, 'canWrite' | 'canManage' | 'restricted'>, isEmpty: boolean): MenuItem[] {
  const items: MenuItem[] = [];
  if (f.canWrite) {
    items.push(
      { action: 'newDashboardHere', label: 'New dashboard here' },
      { action: 'newSubfolder', label: 'New subfolder' },
      { action: 'rename', label: 'Rename…' },
    );
  }
  if (f.canManage) {
    items.push(
      f.restricted ? { action: 'unrestrict', label: 'Open access' } : { action: 'restrict', label: 'Restrict access' },
      { action: 'access', label: 'Access…' },
      isEmpty
        ? { action: 'deleteFolder', label: 'Delete', destructive: true }
        : {
          action: 'deleteFolder', label: 'Delete', destructive: true, disabled: true, hint: 'Only an empty folder can be deleted',
        },
    );
  }
  return items;
}

/** A dashboard's menu: anyone who sees it opens it; `write` on it (and somewhere to go) moves it. */
export function dashboardMenu(canWrite: boolean, hasTargets: boolean): MenuItem[] {
  const items: MenuItem[] = [{ action: 'open', label: 'Open' }];
  if (canWrite && hasTargets) items.push({ action: 'move', label: 'Move to…' });
  return items;
}
