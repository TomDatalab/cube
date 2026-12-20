import {
  DragEvent as ReactDragEvent, KeyboardEvent as ReactKeyboardEvent, MouseEvent as ReactMouseEvent, useContext, useEffect, useMemo, useRef, useState,
} from 'react';
import { useHistory, useParams } from 'react-router-dom';
import {
  Input, Layout, Spin,
} from 'antd';
import type { DataNode } from 'antd/lib/tree';
import {
  Check, ChevronRight, FileUp, LayoutGrid, Lock, Plus, SquareStack,
} from 'lucide-react';

import { Button as UiButton } from '@/components/ui/button';
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import {
  EmptyState, FormDialog, notify, SimpleSelect,
} from '@/components/kit';

import { Tree } from '../../components';
import { Alert, CubeLoader } from '../../atoms';
import { usePlaygroundContext, useRbac } from '../../hooks';
import { NameDialog } from '../Admin/NameDialog';
import { PanelToggle } from '../Schema/PanelToggle';
import { ResizeHandle } from '../Schema/ResizeHandle';
import { useCollapsed } from '../Schema/useCollapsed';
import { useResizable } from '../Schema/useResizable';
import './grid.css';
import {
  createFolder, createObject, DashboardSummary, deleteFolder, Folder, listFolders, listObjects, listWorkspaces,
  moveDashboard, updateFolder, WorkspaceSummary,
} from './dashboards';
import {
  DASHBOARD_KIND, FORM_KIND, KindContext, ObjectKind,
} from './objectKinds';
import { FolderGlyph } from './fileIcons';
import { ExplorerOverview } from './ExplorerOverview';
import { FolderAccessDialog } from './FolderAccessDialog';
import { useDashboardCharts } from './dashboardPreview';
import { PanelItems, THUMBNAIL_VIEWS } from './PanelItems';
import {
  loadSort, loadView, nextSort, saveSort, saveView, Sort, SortKey, sortItems, VIEW_MODES, ViewMode,
} from './panelView';
import {
  buildFolderTree, canDropDashboard, dashboardMenu, folderMenu, folderPaths, folderTrail, levelOf, MenuAction, MenuItem, moveTargets, TreeItem,
  workspaceMenu,
} from './folderTree';
import { readTextFile } from './xml';
import { useScope } from '../../hooks/scope';
import { scopeWorkspaces } from '../../shared/scope';

const { Content, Sider } = Layout;

export { DASHBOARDS_PATH } from './objectKinds';
// The Data Model tree's sizes.
const TREE_WIDTH = { initial: 300, min: 220, max: 560 };

// `canWrite`: `write_objects` on the workspace (create at its root).
type Loaded = { dashboards: DashboardSummary[]; canWrite: boolean; folders: Folder[] };
type Listing = Loaded | { error: string } | 'loading';

const loaded = (l: Listing | undefined): Loaded | null => (l && l !== 'loading' && 'dashboards' in l ? l : null);

/** The folders of a workspace; none from a server without folders (404). */
async function foldersOf(basePath: string, workspaceId: string, kind: string): Promise<Folder[]> {
  try {
    return await listFolders(basePath, workspaceId, kind);
  } catch (e: any) {
    if (e?.status === 404) return [];
    throw e;
  }
}

// The row a context menu is for, by its tree key.
type Target =
  | { kind: 'workspace'; workspace: WorkspaceSummary }
  | { kind: 'folder'; workspace: WorkspaceSummary; folder: Folder; empty: boolean }
  | { kind: 'dashboard'; workspace: WorkspaceSummary; dashboard: DashboardSummary };

/** The items of a row's context menu: only what the caller's permissions allow. */
export function menuFor(target: Target, listing: Listing | undefined): MenuItem[] {
  const l = loaded(listing);
  if (target.kind === 'workspace') return l ? workspaceMenu(l.canWrite) : [];
  if (target.kind === 'folder') return folderMenu(target.folder, target.empty);
  return dashboardMenu(target.dashboard.canWrite, Boolean(l && moveTargets(l.folders, target.dashboard, l.canWrite).length));
}

/** Workspaces by organization, both by name. */
export function byOrganization(workspaces: WorkspaceSummary[]) {
  const orgs = new Map<string, { id: string; name: string; workspaces: WorkspaceSummary[] }>();
  workspaces.forEach((w) => {
    const org = orgs.get(w.organizationId) ?? { id: w.organizationId, name: w.organizationName || w.organizationId, workspaces: [] };
    org.workspaces.push(w);
    orgs.set(w.organizationId, org);
  });
  const sorted = [...orgs.values()].sort((a, b) => a.name.localeCompare(b.name));
  sorted.forEach((o) => o.workspaces.sort((a, b) => a.name.localeCompare(b.name)));
  return sorted;
}


// A tree row as the Data Model draws them: an icon, the name, a count.
function Title({
  icon, text, extra, kind, nodeKey, badge, dnd,
}: {
  icon?: JSX.Element; text: string; extra?: string; kind: string; nodeKey?: string; badge?: JSX.Element;
  // Drag (a dashboard) or drop (a folder or workspace) handlers.
  dnd?: Record<string, any>;
}) {
  const over = dnd?.['data-drop-over'] === 'true';
  return (
    <span
      className={`schema-tree-title ${over ? `tw:rounded ${DROP}` : ''}`}
      title={text}
      data-testid={`tree-${kind}`}
      data-node-key={nodeKey}
      {...dnd}
    >
      {icon ? <span className={`schema-tree-icon schema-tree-icon-${kind}`}>{icon}</span> : null}
      <span className="schema-tree-label">{text}</span>
      {badge}
      {extra ? <span className="schema-tree-column-type">{extra}</span> : null}
    </span>
  );
}

// A dashboard being dragged, in the panel or the tree.
const DRAG_TYPE = 'application/x-cube-dashboard';

const DROP = 'tw:bg-primary/15 tw:outline-2 tw:outline-dashed tw:outline-primary tw:-outline-offset-2';

const SORT_OPTIONS: { key: SortKey; label: string }[] = [
  { key: 'name', label: 'Name' },
  { key: 'modified', label: 'Date modified' },
  { key: 'type', label: 'Type' },
  { key: 'modifiedBy', label: 'Modified by' },
];

const menuKey = (e: ReactKeyboardEvent) => (e.key === 'F10' && e.shiftKey) || e.key === 'ContextMenu';

// The right panel for a workspace: one level of it (the root or a folder), its folders first and
// then its dashboards. A folder opens on click; the trail above goes back up. A dashboard the caller
// writes drags onto a folder, or onto a step of the trail (the root included).
function DashboardList({
  basePath, workspace, listing, tree, folderId, onEnter, onOpen, onNew, onImport, onMenu, dropZone, dragSource, dragged,
}: {
  basePath: string;
  workspace: WorkspaceSummary;
  listing: Listing | undefined;
  tree: TreeItem[];
  folderId: string | null;
  onEnter: (folderId: string | null) => void;
  onOpen: (id: string) => void;
  onNew: (folder: Folder | null) => void;
  onImport: () => void;
  onMenu: (key: string, at: { x: number; y: number }) => void;
  dropZone: (folderId: string | null) => Record<string, any>;
  dragSource: (d: DashboardSummary) => Record<string, any>;
  dragged: DashboardSummary | null;
}) {
  const kind = useContext(KindContext);
  const l = loaded(listing);
  const folders = l?.folders ?? [];
  const trail = useMemo(() => folderTrail(folders, folderId), [folders, folderId]);
  const here = trail.length ? trail[trail.length - 1] : null;
  const items = useMemo(() => levelOf(tree, here?.id ?? null), [tree, here]);
  // The view and the order, remembered in this browser.
  const [view, setView] = useState<ViewMode>(loadView);
  const [sort, setSort] = useState<Sort>(loadSort);
  const sorted = useMemo(() => sortItems(items, sort), [items, sort]);
  // The real thumbnails of this level's dashboards, in the icon views.
  const levelDashboards = useMemo(
    () => items.flatMap((it) => (it.kind === 'dashboard' ? [it.dashboard] : [])),
    [items],
  );
  const previews = useDashboardCharts(basePath, levelDashboards, kind.thumbnails && THUMBNAIL_VIEWS.includes(view));
  const changeView = (mode: ViewMode) => {
    setView(mode);
    saveView(mode);
  };
  const changeSort = (next: Sort) => {
    setSort(next);
    saveSort(next);
  };
  if (!listing || listing === 'loading') return <CubeLoader />;
  if ('error' in listing) return <Alert type="error" message={`Could not list the ${kind.plural}`} description={listing.error} />;

  const canWriteHere = here ? here.canWrite : listing.canWrite;
  const isOver = (target: string | null) => dropZone(target)['data-drop-over'] === 'true';
  const folderCount = items.filter((it) => it.kind === 'folder').length;
  const dashboardCount = items.length - folderCount;

  // What an item does, in every view: a folder opens and takes drops, a dashboard opens and drags;
  // both open their menu on right click or Shift+F10.
  const itemProps = (it: TreeItem): Record<string, any> => {
    const menuKeyOf = it.kind === 'folder' ? `folder:${it.folder.id}` : `dash:${it.dashboard.id}`;
    const common = {
      onContextMenu: (e: ReactMouseEvent) => {
        e.preventDefault();
        onMenu(menuKeyOf, { x: e.clientX, y: e.clientY });
      },
      onKeyDown: (e: ReactKeyboardEvent) => {
        if (menuKey(e)) {
          e.preventDefault();
          const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
          onMenu(menuKeyOf, { x: r.left + 16, y: r.bottom });
        }
      },
    };
    if (it.kind === 'folder') {
      const f = it.folder;
      const drop = { ...dropZone(f.id) };
      delete drop['data-drop-over'];
      return {
        ...common,
        ...drop,
        'data-slot': 'folder-list-item',
        'data-folder-id': f.id,
        onClick: () => onEnter(f.id),
        className: isOver(f.id) ? DROP : '',
      };
    }
    const d = it.dashboard;
    return {
      ...common,
      ...dragSource(d),
      'data-slot': 'dashboard-list-item',
      onClick: () => onOpen(d.id),
      className: dragged?.id === d.id ? 'tw:opacity-50' : '',
    };
  };

  return (
    <div data-testid="dashboard-list" className="tw:flex tw:flex-col tw:gap-3">
      <div className="tw:flex tw:items-center tw:justify-between tw:gap-3">
        <h4 className="tw:m-0 tw:mr-auto tw:text-lg tw:font-medium">{`${kind.Plural} of ${workspace.organizationName} / ${workspace.name} (${listing.dashboards.length})`}</h4>
        <UiButton
          disabled={!canWriteHere}
          title={canWriteHere ? undefined : `Your role here reads ${kind.plural} only`}
          onClick={() => onNew(here)}
          data-testid={`new-in-${workspace.id}`}
        >
          <Plus />
          {`New ${kind.noun}`}
        </UiButton>
        <UiButton variant="outline" disabled={!listing.canWrite} onClick={onImport} data-testid={`import-in-${workspace.id}`}>
          <FileUp />
          Import XML
        </UiButton>
        <DropdownMenu modal={false}>
          <DropdownMenuTrigger asChild>
            <UiButton variant="outline" data-testid="view-menu" aria-label={`View: ${VIEW_MODES.find((m) => m.mode === view)?.label}`}>
              <LayoutGrid />
              View
            </UiButton>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end">
            <DropdownMenuLabel>View</DropdownMenuLabel>
            {VIEW_MODES.map((m) => (
              <DropdownMenuItem key={m.mode} data-testid={`view-${m.mode}`} onSelect={() => changeView(m.mode)} aria-checked={view === m.mode} role="menuitemradio">
                <Check className={view === m.mode ? '' : 'tw:invisible'} />
                {m.label}
              </DropdownMenuItem>
            ))}
            <DropdownMenuSeparator />
            <DropdownMenuLabel>Sort by</DropdownMenuLabel>
            {SORT_OPTIONS.map((o) => (
              <DropdownMenuItem key={o.key} data-testid={`sortby-${o.key}`} onSelect={() => changeSort({ key: o.key, desc: sort.desc })} aria-checked={sort.key === o.key} role="menuitemradio">
                <Check className={sort.key === o.key ? '' : 'tw:invisible'} />
                {o.label}
              </DropdownMenuItem>
            ))}
            <DropdownMenuSeparator />
            {[false, true].map((desc) => (
              <DropdownMenuItem key={String(desc)} data-testid={`sortdir-${desc ? 'desc' : 'asc'}`} onSelect={() => changeSort({ key: sort.key, desc })} aria-checked={sort.desc === desc} role="menuitemradio">
                <Check className={sort.desc === desc ? '' : 'tw:invisible'} />
                {desc ? 'Descending' : 'Ascending'}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>

      <nav aria-label="Folder" data-testid="folder-trail" className="tw:flex tw:flex-wrap tw:items-center tw:gap-1 tw:text-sm">
        {[null, ...trail].map((f, i) => {
          const target = f?.id ?? null;
          const last = i === trail.length;
          return (
            <span key={target ?? 'root'} className="tw:flex tw:items-center tw:gap-1">
              {i > 0 ? <ChevronRight className="tw:size-3.5 tw:text-muted-foreground" aria-hidden /> : null}
              <button
                type="button"
                data-testid="folder-trail-step"
                aria-current={last ? 'location' : undefined}
                className={`tw:flex tw:cursor-pointer tw:items-center tw:gap-1 tw:rounded tw:border-0 tw:bg-transparent tw:px-1.5 tw:py-0.5 tw:hover:bg-accent ${last ? 'tw:font-medium tw:text-foreground' : 'tw:text-muted-foreground'} ${isOver(target) ? DROP : ''}`}
                onClick={() => onEnter(target)}
                {...dropZone(target)}
              >
                {f ? <FolderGlyph size={14} /> : <SquareStack className="tw:size-3.5" aria-hidden />}
                {f ? f.name : workspace.name}
                {f?.restricted ? <Lock className="tw:size-3" aria-label="Restricted access" /> : null}
              </button>
            </span>
          );
        })}
      </nav>

      {items.length === 0 ? (
        <EmptyState>
          {here ? 'This folder is empty' : (listing.canWrite ? `No ${kind.plural} yet: ${kind.emptyHint}` : `No ${kind.plural} yet.`)}
        </EmptyState>
      ) : (
        <PanelItems
          items={sorted}
          mode={view}
          sort={sort}
          onSort={(k) => changeSort(nextSort(sort, k))}
          itemProps={itemProps}
          label={`${folderCount} folders, ${dashboardCount} ${kind.plural}`}
          previews={previews}
        />
      )}
    </div>
  );
}

// Moves a dashboard: the root or a folder the caller writes.
function MoveDialog({
  target, listing, onSubmit, onClose,
}: {
  target: { workspace: WorkspaceSummary; dashboard: DashboardSummary } | null;
  listing: Listing | undefined;
  onSubmit: (folderId: string | null) => Promise<unknown>;
  onClose: () => void;
}) {
  const ROOT = '__root__';
  const kind = useContext(KindContext);
  const [picked, setPicked] = useState<string | undefined>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const l = loaded(listing);
  const options = target && l
    ? moveTargets(l.folders, target.dashboard, l.canWrite).map((t) => ({ value: t.folderId ?? ROOT, label: t.label }))
    : [];

  useEffect(() => {
    setPicked(undefined);
    setError(null);
  }, [target?.dashboard.id]);

  async function submit() {
    if (!picked) {
      setError('Pick where to move it');
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSubmit(picked === ROOT ? null : picked);
      onClose();
    } catch (e: any) {
      setError(e?.message || `Could not move the ${kind.noun}`);
    } finally {
      setSaving(false);
    }
  }

  return (
    <FormDialog
      open={target != null}
      title={target ? `Move ${target.dashboard.name}` : ''}
      description="Its access becomes the destination's."
      onClose={onClose}
      onOk={submit}
      okText="Move"
      saving={saving}
    >
      <div className="tw:flex tw:flex-col tw:gap-2" data-testid="move-dialog">
        <SimpleSelect id="move-target" value={picked} options={options} placeholder="Folder" onChange={setPicked} />
        {error ? <p className="tw:m-0 tw:text-sm tw:text-destructive">{error}</p> : null}
      </div>
    </FormDialog>
  );
}

// Asks before deleting a folder; the server's message (e.g. not empty) stays in the dialog.
function DeleteFolderDialog({
  folder, onSubmit, onClose,
}: { folder: Folder | null; onSubmit: () => Promise<unknown>; onClose: () => void }) {
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => setError(null), [folder?.id]);
  return (
    <FormDialog
      open={folder != null}
      title={folder ? `Delete the folder ${folder.name}?` : ''}
      description="Only an empty folder can be deleted; its rules are deleted with it."
      onClose={onClose}
      okText="Delete"
      saving={saving}
      onOk={async () => {
        setSaving(true);
        setError(null);
        try {
          await onSubmit();
          onClose();
        } catch (e: any) {
          setError(e?.message || 'Could not delete the folder');
        } finally {
          setSaving(false);
        }
      }}
    >
      {error ? <p className="tw:m-0 tw:text-sm tw:text-destructive">{error}</p> : <span />}
    </FormDialog>
  );
}

const isMenuKey = (e: ReactKeyboardEvent) => (e.key === 'F10' && e.shiftKey) || e.key === 'ContextMenu';

type MenuState = { x: number; y: number; key: string };
type FolderIn = { workspace: WorkspaceSummary; folder: Folder | null };

export function DashboardsPage() {
  return <ObjectsPage kind={DASHBOARD_KIND} />;
}

export function FormsPage() {
  return <ObjectsPage kind={FORM_KIND} />;
}

/** The page of a kind of workspace object (dashboards, forms): its workspaces, folders and items. */
export function ObjectsPage({ kind }: { kind: ObjectKind }) {
  return (
    <KindContext.Provider value={kind}>
      <ObjectsPageBody />
    </KindContext.Provider>
  );
}

function ObjectsPageBody() {
  const kind = useContext(KindContext);
  const DASHBOARDS_PATH = kind.path;
  const { Editor, Glyph } = kind;
  const { session } = useRbac();
  const context = usePlaygroundContext();
  const basePath = (context?.basePath || '').replace(/\/$/, '');
  const history = useHistory();
  const { id } = useParams<{ id?: string }>();

  const [treeCollapsed, toggleTree] = useCollapsed('cubePlayground.dashboardsTreeCollapsed');
  const [treeWidth, setTreeWidth] = useResizable('cubePlayground.dashboardsTreeWidth', TREE_WIDTH.initial, TREE_WIDTH.min, TREE_WIDTH.max);
  const [allWorkspaces, setWorkspaces] = useState<WorkspaceSummary[] | null>(null);
  // Only what the top bar's scope shows: a workspace, or an organization.
  const scope = useScope(basePath);
  const workspaces = useMemo(
    () => allWorkspaces && scopeWorkspaces(allWorkspaces, scope),
    [allWorkspaces, scope.workspace, scope.organizationId], // eslint-disable-line react-hooks/exhaustive-deps
  );
  const [error, setError] = useState<string | null>(null);
  const [expandedKeys, setExpandedKeys] = useState<string[]>([]);
  const [listings, setListings] = useState<Record<string, Listing>>({});
  const [search, setSearch] = useState('');
  const [selectedWs, setSelectedWs] = useState<string | null>(null);
  // The folder the right panel shows (null: the workspace's root).
  const [panelFolder, setPanelFolder] = useState<string | null>(null);
  // The dashboard being dragged (panel or tree), and the drop target under the pointer: a folder id,
  // '' for a workspace's root.
  const [dragged, setDragged] = useState<DashboardSummary | null>(null);
  const [over, setOver] = useState<string | null>(null);
  // New dashboard in the workspace's root, or in a folder.
  const [creatingIn, setCreatingIn] = useState<FolderIn | null>(null);
  // New folder at the root (`folder` null), or a subfolder of `folder`.
  const [newFolderIn, setNewFolderIn] = useState<FolderIn | null>(null);
  const [renaming, setRenaming] = useState<{ workspace: WorkspaceSummary; folder: Folder } | null>(null);
  const [deleting, setDeleting] = useState<{ workspace: WorkspaceSummary; folder: Folder } | null>(null);
  const [moving, setMoving] = useState<{ workspace: WorkspaceSummary; dashboard: DashboardSummary } | null>(null);
  const [access, setAccess] = useState<{ workspace: WorkspaceSummary; folder: Folder } | null>(null);
  const [menu, setMenu] = useState<MenuState | null>(null);
  // The tree row the keyboard is on (arrow keys), for Shift+F10.
  const [activeKey, setActiveKey] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const importInput = useRef<HTMLInputElement>(null);
  const importTarget = useRef<WorkspaceSummary | null>(null);
  const treeBox = useRef<HTMLDivElement>(null);
  const treeRef = useRef<any>(null);
  // Where focus goes back when the menu closes without opening a dialog.
  const returnFocus = useRef<HTMLElement | null>(null);
  const openedDialog = useRef(false);
  const lastMenuKey = useRef<string | null>(null);

  useEffect(() => {
    if (!session) return undefined;
    let live = true;
    listWorkspaces(basePath).then(
      (ws) => {
        if (!live) return;
        setWorkspaces(ws);
      },
      (e) => live && setError(e?.message || 'Could not list the workspaces')
    );
    return () => {
      live = false;
    };
  }, [basePath, session?.token]);

  const loadListing = (workspaceId: string) => {
    setListings((l) => ({ ...l, [workspaceId]: l[workspaceId] && l[workspaceId] !== 'loading' && 'dashboards' in l[workspaceId] ? l[workspaceId] : 'loading' }));
    return Promise.all([listObjects(basePath, workspaceId, kind.type), foldersOf(basePath, workspaceId, kind.type)]).then(
      ([r, folders]) => setListings((l) => ({ ...l, [workspaceId]: { ...r, folders } })),
      (e) => setListings((l) => ({ ...l, [workspaceId]: { error: e?.message || `Could not list the ${kind.plural}` } }))
    );
  };

  const term = search.trim().toLowerCase();
  const orgs = useMemo(() => byOrganization(workspaces ?? []).map((o) => ({
    ...o,
    workspaces: o.workspaces.filter((w) => !term || w.name.toLowerCase().includes(term) || o.name.toLowerCase().includes(term)),
  })).filter((o) => o.workspaces.length), [workspaces, term]);
  const wsById = useMemo(() => new Map((workspaces ?? []).map((w) => [w.id, w])), [workspaces]);

  const overviewListings = useMemo(() => {
    const out: Record<string, Loaded> = {};
    Object.entries(listings).forEach(([ws, l]) => {
      const ok = loaded(l);
      if (ok) out[ws] = ok;
    });
    return out;
  }, [listings]);
  // The overview counts every workspace: their listings load while it shows.
  const showsOverview = !id && !selectedWs;
  useEffect(() => {
    if (!showsOverview || !workspaces) return;
    workspaces.forEach((w) => {
      if (!listings[w.id]) loadListing(w.id);
    });
  }, [showsOverview, workspaces]); // eslint-disable-line react-hooks/exhaustive-deps

  // Each loaded workspace's tree, and every row by its key.
  const trees = useMemo(() => {
    const out = new Map<string, TreeItem[]>();
    Object.entries(listings).forEach(([ws, l]) => {
      const ok = loaded(l);
      if (ok) out.set(ws, buildFolderTree(ok.folders, ok.dashboards));
    });
    return out;
  }, [listings]);
  const targets = useMemo(() => {
    const out = new Map<string, Target>();
    (workspaces ?? []).forEach((w) => {
      out.set(`ws:${w.id}`, { kind: 'workspace', workspace: w });
      const visit = (items: TreeItem[]) => items.forEach((it) => {
        if (it.kind === 'folder') {
          out.set(`folder:${it.folder.id}`, {
            kind: 'folder', workspace: w, folder: it.folder, empty: it.children.length === 0,
          });
          visit(it.children);
        } else {
          out.set(`dash:${it.dashboard.id}`, { kind: 'dashboard', workspace: w, dashboard: it.dashboard });
        }
      });
      visit(trees.get(w.id) ?? []);
    });
    return out;
  }, [workspaces, trees]);

  const toNodes = (ws: string, items: TreeItem[]): DataNode[] => items.map((it) => {
    if (it.kind === 'folder') {
      const key = `folder:${it.folder.id}`;
      return {
        key,
        title: (
          <Title
            kind="folder"
            nodeKey={key}
            icon={<FolderGlyph size={16} />}
            text={it.folder.name}
            dnd={dropZone(ws, it.folder.id)}
            badge={it.folder.restricted ? (
              <span className="schema-tree-icon" title="Restricted access" aria-label="Restricted access" data-testid="folder-restricted">
                <Lock className="tw:size-3" />
              </span>
            ) : undefined}
          />
        ),
        isLeaf: false,
        children: toNodes(ws, it.children),
      };
    }
    const key = `dash:${it.dashboard.id}`;
    return {
      key,
      title: <Title kind="dashboard" nodeKey={key} icon={<Glyph size={16} />} text={it.dashboard.name} dnd={dragSource(it.dashboard)} />,
      isLeaf: true,
    };
  });

  const treeData: DataNode[] = orgs.map((o) => ({
    key: `org:${o.id}`,
    title: <Title kind="org" text={o.name} extra={`${o.workspaces.length}`} />,
    isLeaf: false,
    children: o.workspaces.map((w) => {
      const l = loaded(listings[w.id]);
      const tree = trees.get(w.id);
      const key = `ws:${w.id}`;
      return {
        key,
        title: <Title kind="workspace" nodeKey={key} icon={<SquareStack />} text={w.name} extra={l ? String(l.dashboards.length) : undefined} dnd={dropZone(w.id, null)} />,
        isLeaf: false,
        children: tree ? toNodes(w.id, tree) : undefined,
      };
    }),
  }));

  // The open dashboard's workspace is the selected one too.
  const selectedKey = id ? `dash:${id}` : (selectedWs ? `ws:${selectedWs}` : null);

  const expand = (...keys: string[]) => setExpandedKeys((k) => [...new Set([...k, ...keys])]);

  // One organization shown: its workspaces show at once; one workspace
  // shown (the one the top bar chose): it opens.
  useEffect(() => {
    if (!workspaces) return;
    const orgs = [...new Set(workspaces.map((w) => w.organizationId))];
    if (orgs.length === 1) expand(`org:${orgs[0]}`);
    if (workspaces.length === 1 && !id) {
      setSelectedWs((current) => current ?? workspaces[0].id);
      expand(`ws:${workspaces[0].id}`);
    }
  }, [workspaces]); // eslint-disable-line react-hooks/exhaustive-deps

  // The handlers that make an element a drop target for the dragged dashboard: `folderId` in
  // `workspaceId` (null = its root). Native drag and drop, the same in the panel and the tree
  // (rc-tree only lets a row receive a drop when the row itself drags).
  function dropZone(workspaceId: string, folderId: string | null) {
    const accepts = () => {
      const l = loaded(listings[workspaceId]);
      return Boolean(dragged && l && dragged.workspaceId === workspaceId && canDropDashboard(dragged, folderId, l.folders, l.canWrite));
    };
    const key = folderId ?? `ws:${workspaceId}`;
    return {
      onDragOver: (e: ReactDragEvent) => {
        if (!accepts()) return;
        e.preventDefault();
        e.dataTransfer.dropEffect = 'move';
        if (over !== key) setOver(key);
      },
      onDragLeave: () => setOver((o) => (o === key ? null : o)),
      onDrop: (e: ReactDragEvent) => {
        e.preventDefault();
        e.stopPropagation();
        const d = dragged;
        const ok = accepts();
        setOver(null);
        setDragged(null);
        if (d && ok) dropDashboard(d, folderId);
      },
      'data-drop-over': over === key ? 'true' : undefined,
    };
  }

  // The handlers that make a dashboard row drag (when the caller writes it).
  function dragSource(d: DashboardSummary) {
    return {
      draggable: d.canWrite,
      onDragStart: (e: ReactDragEvent) => {
        if (!d.canWrite) return;
        e.stopPropagation();
        e.dataTransfer.setData(DRAG_TYPE, d.id);
        e.dataTransfer.effectAllowed = 'move';
        setDragged(d);
      },
      onDragEnd: () => {
        setDragged(null);
        setOver(null);
      },
    };
  }

  async function dropDashboard(d: DashboardSummary, folderId: string | null) {
    try {
      await moveDashboard(basePath, d.id, folderId);
      const l = loaded(listings[d.workspaceId]);
      const where = folderId ? (l?.folders.find((f) => f.id === folderId)?.name ?? 'the folder') : 'the workspace root';
      notify.success(`${d.name} moved to ${where}`);
      if (folderId) expand(`folder:${folderId}`);
    } catch (e: any) {
      notify.error(e?.message || `Could not move ${d.name}`);
    }
    await loadListing(d.workspaceId);
  }

  function openMenu(key: string, at: { x: number; y: number }) {
    const target = targets.get(key);
    if (!target) return;
    if (target.kind === 'workspace' && !listings[target.workspace.id]) loadListing(target.workspace.id);
    returnFocus.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    openedDialog.current = false;
    lastMenuKey.current = key;
    setMenu({ ...at, key });
  }

  // Shift+F10 or the Menu key on the tree's keyboard row (or the selected one).
  function openMenuFromKeyboard() {
    const key = activeKey ?? selectedKey;
    if (!key) return;
    const row = Array.from(treeBox.current?.querySelectorAll('[data-node-key]') ?? []).find((el) => el.getAttribute('data-node-key') === key);
    const r = row?.getBoundingClientRect();
    openMenu(key, r ? { x: r.left + 16, y: r.bottom } : { x: 24, y: 120 });
  }

  async function runAction(action: MenuAction, target: Target) {
    const dialog = (fn: () => void) => {
      openedDialog.current = true;
      fn();
    };
    const ws = target.workspace;
    switch (action) {
      case 'newDashboard':
        dialog(() => setCreatingIn({ workspace: ws, folder: null }));
        break;
      case 'newFolder':
        dialog(() => setNewFolderIn({ workspace: ws, folder: null }));
        break;
      case 'import':
        importTarget.current = ws;
        importInput.current?.click();
        break;
      case 'newDashboardHere':
        if (target.kind === 'folder') dialog(() => setCreatingIn({ workspace: ws, folder: target.folder }));
        break;
      case 'newSubfolder':
        if (target.kind === 'folder') dialog(() => setNewFolderIn({ workspace: ws, folder: target.folder }));
        break;
      case 'rename':
        if (target.kind === 'folder') dialog(() => setRenaming({ workspace: ws, folder: target.folder }));
        break;
      case 'access':
        if (target.kind === 'folder') dialog(() => setAccess({ workspace: ws, folder: target.folder }));
        break;
      case 'deleteFolder':
        if (target.kind === 'folder') dialog(() => setDeleting({ workspace: ws, folder: target.folder }));
        break;
      case 'restrict':
      case 'unrestrict':
        if (target.kind !== 'folder') break;
        try {
          await updateFolder(basePath, target.folder.id, { restricted: action === 'restrict' });
          notify.success(action === 'restrict'
            ? `${target.folder.name} is restricted: only its rules' members and the workspace's managers see it`
            : `${target.folder.name} is open: it has the access of the folder or workspace above it`);
          await loadListing(ws.id);
        } catch (e: any) {
          notify.error(e?.message || 'Could not change the folder\'s access');
        }
        break;
      case 'open':
        if (target.kind === 'dashboard') history.push(`${DASHBOARDS_PATH}/${target.dashboard.id}`);
        break;
      case 'move':
        if (target.kind === 'dashboard') dialog(() => setMoving({ workspace: ws, dashboard: target.dashboard }));
        break;
      default:
        break;
    }
  }

  async function create(name: string) {
    if (!creatingIn) return;
    const { workspace: ws, folder } = creatingIn;
    const d = await createObject(basePath, ws.id, kind.type, name, kind.emptyContent(), folder?.id ?? null);
    await loadListing(ws.id);
    expand(`org:${ws.organizationId}`, `ws:${ws.id}`, ...(folder ? [`folder:${folder.id}`] : []));
    history.push(`${DASHBOARDS_PATH}/${d.id}`);
  }

  async function addFolder(name: string) {
    if (!newFolderIn) return;
    const { workspace: ws, folder: parent } = newFolderIn;
    const f = await createFolder(basePath, ws.id, { name, parentId: parent?.id ?? null, kind: kind.type });
    await loadListing(ws.id);
    expand(`org:${ws.organizationId}`, `ws:${ws.id}`, ...(parent ? [`folder:${parent.id}`] : []), `folder:${f.id}`);
  }

  // An exported XML as a new dashboard of the workspace (its root).
  async function importInto(ws: WorkspaceSummary, file: File) {
    setImporting(true);
    try {
      const parsed = kind.importXml(await readTextFile(file));
      const d = await createObject(basePath, ws.id, kind.type, parsed.name, parsed.content);
      await loadListing(ws.id);
      expand(`org:${ws.organizationId}`, `ws:${ws.id}`);
      notify.success(`Imported "${parsed.name}" with ${parsed.summary}`);
      parsed.warnings.forEach((w) => notify.info(w));
      history.push(`${DASHBOARDS_PATH}/${d.id}`);
    } catch (e: any) {
      notify.error(e?.message || 'Could not import the file');
    } finally {
      setImporting(false);
      if (importInput.current) importInput.current.value = '';
    }
  }

  if (!session) {
    return <EmptyState>{`${kind.Plural} need RBAC: sign in to build them in your workspaces.`}</EmptyState>;
  }

  const menuTarget = menu ? targets.get(menu.key) : undefined;
  const menuListing = menuTarget ? listings[menuTarget.workspace.id] : undefined;
  const menuItems = (menuTarget ? menuFor(menuTarget, menuListing) : [])
    .map((item) => ({ ...item, label: item.label.replace('dashboard', kind.noun) }));
  const menuName = (t: Target) => {
    if (t.kind === 'workspace') return `${t.workspace.organizationName} / ${t.workspace.name}`;
    return t.kind === 'folder' ? t.folder.name : t.dashboard.name;
  };

  const renderTree = () => {
    if (error) return <Alert data-testid="dashboards-error" message="Error while loading the workspaces" description={error} type="error" />;
    if (!workspaces) return <CubeLoader />;
    if (!treeData.length) {
      return <Alert message="No workspace" description={term ? 'No workspace matches' : 'You are in no workspace yet'} type="warning" />;
    }
    return (
      // Shift+F10 / the Menu key open the keyboard row's menu.
      // eslint-disable-next-line jsx-a11y/no-static-element-interactions
      <div
        ref={treeBox}
        className="dashboards-tree"
        onKeyDown={(e) => {
          if (isMenuKey(e)) {
            e.preventDefault();
            openMenuFromKeyboard();
          }
        }}
        onContextMenu={(e: ReactMouseEvent) => {
          // The keyboard's context menu event lands on the tree's focused input, not on a row.
          const el = e.target as HTMLElement;
          if (!el.closest('.ant-tree-treenode') && el === document.activeElement) {
            e.preventDefault();
            openMenuFromKeyboard();
          }
        }}
      >
        <Tree
          ref={treeRef}
          treeData={treeData}
          expandedKeys={expandedKeys}
          onExpand={(keys: any) => setExpandedKeys(keys.map(String))}
          onActiveChange={(key: any) => setActiveKey(key == null ? null : String(key))}
          loadData={async (node: DataNode) => {
            const key = String(node.key);
            if (key.startsWith('ws:') && !listings[key.slice(3)]) await loadListing(key.slice(3));
          }}
          onRightClick={({ event, node }: { event: ReactMouseEvent; node: DataNode }) => {
            event.preventDefault();
            openMenu(String(node.key), { x: event.clientX, y: event.clientY });
          }}
          selectedKeys={selectedKey ? [selectedKey] : []}
          onSelect={(keys: any[], info: any) => {
            const key = String(keys[0] ?? info?.node?.key ?? '');
            // The clicked row is the keyboard's too: Shift+F10 opens its menu, the arrows go on from it.
            setActiveKey(key || null);
            treeBox.current?.querySelector('input')?.focus({ preventScroll: true });
            // rc-tree keeps its arrow-key row to itself; this is its own setter.
            if (key) treeRef.current?.onActiveChange?.(key);
            if (key.startsWith('dash:')) {
              history.push(`${DASHBOARDS_PATH}/${key.slice(5)}`);
            } else if (key.startsWith('folder:')) {
              // A folder opens or closes; its workspace shows on the right.
              const t = targets.get(key);
              setExpandedKeys((k) => (k.includes(key) ? k.filter((x) => x !== key) : [...k, key]));
              if (t) setSelectedWs(t.workspace.id);
              // The panel opens the folder.
              setPanelFolder(key.slice(7));
              if (id) history.push(DASHBOARDS_PATH);
            } else if (key.startsWith('org:')) {
              // An organization brings the overview back.
              setSelectedWs(null);
              setPanelFolder(null);
              if (id) history.push(DASHBOARDS_PATH);
            } else if (key.startsWith('ws:')) {
              const ws = key.slice(3);
              setSelectedWs(ws);
              setPanelFolder(null);
              if (!listings[ws]) loadListing(ws);
              if (id) history.push(DASHBOARDS_PATH);
            }
          }}
        />
      </div>
    );
  };

  const selected = selectedWs ? wsById.get(selectedWs) : undefined;
  const selectedListing = selected ? listings[selected.id] : undefined;
  const canWriteSelected = Boolean(loaded(selectedListing)?.canWrite);

  return (
    // The window's height below the app header: the canvas and the tree scroll, not the page.
    <Layout style={{ height: 'calc(100vh - 44px)', overflow: 'hidden' }} className="pg-plain-buttons" data-testid="dashboards-page">
      <Sider
        width={treeWidth}
        style={{ position: 'relative', transition: 'none' }}
        collapsible
        collapsed={treeCollapsed}
        collapsedWidth={48}
        trigger={null}
        className="schema-sidebar"
      >
        {treeCollapsed ? (
          <div style={{ display: 'flex', justifyContent: 'center', padding: 8 }}>
            <PanelToggle collapsed onToggle={toggleTree} label={`the ${kind.plural} tree`} />
          </div>
        ) : (
          <>
            <div style={{
              display: 'flex', flexWrap: 'wrap', gap: 8, padding: 8, alignItems: 'center',
            }}
            >
              <Input
                allowClear
                style={{ flex: '1 1 80px', minWidth: 0 }}
                placeholder="Search"
                value={search}
                onChange={(e) => setSearch(e.target.value)}
                suffix={workspaces || error ? undefined : <Spin size="small" />}
              />
              <UiButton
                disabled={!canWriteSelected}
                title={selected ? undefined : 'Select a workspace first'}
                onClick={() => selected && setCreatingIn({ workspace: selected, folder: null })}
                data-testid="new-dashboard"
              >
                <Plus />
                {`New ${kind.noun}`}
              </UiButton>
              <UiButton
                variant="outline"
                size="icon"
                disabled={!canWriteSelected || importing}
                aria-label={`Import a ${kind.noun} from XML`}
                title={selected ? `Import a ${kind.noun} from XML` : 'Select a workspace first'}
                onClick={() => {
                  importTarget.current = selected ?? null;
                  importInput.current?.click();
                }}
                data-testid="import-dashboard"
              >
                <FileUp />
              </UiButton>

              <PanelToggle collapsed={false} onToggle={toggleTree} label={`the ${kind.plural} tree`} className="tw:ml-auto" />
            </div>
            {renderTree()}
            <ResizeHandle width={treeWidth} min={TREE_WIDTH.min} max={TREE_WIDTH.max} label={`the ${kind.plural} tree`} onResize={setTreeWidth} />
          </>
        )}
      </Sider>

      {id ? (
        <Content style={{ minHeight: 280, display: 'flex', flexDirection: 'column', overflow: 'hidden' }}>
          <Editor
            key={id}
            basePath={basePath}
            id={id}
            onSaved={(d) => {
              loadListing(d.workspaceId);
              setSelectedWs(d.workspaceId);
            }}
            onDeleted={() => {
              Object.keys(listings).forEach(loadListing);
              history.push(DASHBOARDS_PATH);
            }}
          />
        </Content>
      ) : (
        <Content style={{ minHeight: 280, padding: 24 }}>
          {selected ? (
            <DashboardList
              basePath={basePath}
              workspace={selected}
              listing={listings[selected.id]}
              tree={trees.get(selected.id) ?? []}
              folderId={panelFolder}
              onEnter={(f) => {
                setPanelFolder(f);
                if (f) expand(`ws:${selected.id}`, `folder:${f}`);
              }}
              onOpen={(d) => history.push(`${DASHBOARDS_PATH}/${d}`)}
              onNew={(folder) => setCreatingIn({ workspace: selected, folder })}
              onImport={() => {
                importTarget.current = selected;
                importInput.current?.click();
              }}
              onMenu={openMenu}
              dropZone={(f) => dropZone(selected.id, f)}
              dragSource={dragSource}
              dragged={dragged}
            />
          ) : (
            <ExplorerOverview
              kind={kind}
              workspaces={workspaces}
              listings={overviewListings}
              error={error}
              onWorkspace={(w) => {
                setSelectedWs(w.id);
                setPanelFolder(null);
                expand(`org:${w.organizationId}`, `ws:${w.id}`);
              }}
              onItem={(d) => history.push(`${DASHBOARDS_PATH}/${d.id}`)}
            />
          )}
        </Content>
      )}

      {/* The context menu of a workspace, folder or dashboard, at the pointer (or the row, from the keyboard). */}
      <DropdownMenu open={menu != null && menuTarget != null} onOpenChange={(open) => !open && setMenu(null)} modal={false}>
        <DropdownMenuTrigger asChild>
          <span
            aria-hidden
            style={{
              position: 'fixed', left: menu?.x ?? 0, top: menu?.y ?? 0, width: 1, height: 1, pointerEvents: 'none',
            }}
          />
        </DropdownMenuTrigger>
        <DropdownMenuContent
          align="start"
          className="tw:min-w-48"
          data-testid="tree-menu"
          onCloseAutoFocus={(e) => {
            e.preventDefault();
            // A dialog takes the focus itself.
            if (openedDialog.current) return;
            returnFocus.current?.focus();
            // Back in the tree, the arrows go on from the menu's row (rc-tree forgets it on blur).
            if (returnFocus.current && treeBox.current?.contains(returnFocus.current) && lastMenuKey.current) {
              treeRef.current?.onActiveChange?.(lastMenuKey.current);
            }
          }}
        >
          {menuTarget ? (
            <>
              <DropdownMenuLabel className="tw:max-w-64 tw:truncate tw:text-xs tw:text-muted-foreground">{menuName(menuTarget)}</DropdownMenuLabel>
              <DropdownMenuSeparator />
              {menuItems.length ? menuItems.map((item) => (
                <DropdownMenuItem
                  key={item.action}
                  data-testid={`menu-${item.action}`}
                  disabled={item.disabled}
                  variant={item.destructive ? 'destructive' : 'default'}
                  title={item.hint}
                  onSelect={() => runAction(item.action, menuTarget)}
                >
                  {item.label}
                </DropdownMenuItem>
              )) : (
                <DropdownMenuItem disabled>
                  {menuListing === 'loading' || !menuListing ? 'Loading…' : 'Your role only reads here'}
                </DropdownMenuItem>
              )}
            </>
          ) : null}
        </DropdownMenuContent>
      </DropdownMenu>

      {/* Outside the tree, so a collapsed tree still imports from the list. */}
      <input
        ref={importInput}
        type="file"
        accept=".xml,application/xml,text/xml"
        className="tw:hidden"
        data-testid="import-file"
        onChange={(e) => {
          const file = e.target.files?.[0];
          const ws = importTarget.current ?? selected;
          if (file && ws) importInto(ws, file);
        }}
      />
      <NameDialog
        title={creatingIn
          ? `New ${kind.noun} in ${creatingIn.workspace.organizationName} / ${creatingIn.workspace.name}${creatingIn.folder ? ` / ${folderPaths(loaded(listings[creatingIn.workspace.id])?.folders ?? []).get(creatingIn.folder.id) ?? creatingIn.folder.name}` : ''}`
          : null}
        onSubmit={({ name }) => create(name)}
        onClose={() => setCreatingIn(null)}
      />
      <NameDialog
        title={newFolderIn
          ? (newFolderIn.folder ? `New subfolder in ${newFolderIn.folder.name}` : `New folder in ${newFolderIn.workspace.organizationName} / ${newFolderIn.workspace.name}`)
          : null}
        onSubmit={({ name }) => addFolder(name)}
        onClose={() => setNewFolderIn(null)}
      />
      <NameDialog
        title={renaming ? `Rename the folder ${renaming.folder.name}` : null}
        initialName={renaming?.folder.name}
        onSubmit={async ({ name }) => {
          if (!renaming) return;
          await updateFolder(basePath, renaming.folder.id, { name });
          await loadListing(renaming.workspace.id);
        }}
        onClose={() => setRenaming(null)}
      />
      <DeleteFolderDialog
        folder={deleting?.folder ?? null}
        onSubmit={async () => {
          if (!deleting) return;
          await deleteFolder(basePath, deleting.folder.id);
          notify.success(`${deleting.folder.name} deleted`);
          await loadListing(deleting.workspace.id);
        }}
        onClose={() => setDeleting(null)}
      />
      <MoveDialog
        target={moving}
        listing={moving ? listings[moving.workspace.id] : undefined}
        onSubmit={async (folderId) => {
          if (!moving) return;
          await moveDashboard(basePath, moving.dashboard.id, folderId);
          notify.success(`${moving.dashboard.name} moved`);
          await loadListing(moving.workspace.id);
          if (folderId) expand(`folder:${folderId}`);
        }}
        onClose={() => setMoving(null)}
      />
      <FolderAccessDialog
        basePath={basePath}
        target={access}
        onClose={() => {
          const ws = access?.workspace.id;
          setAccess(null);
          // A folder's rules can change what the caller sees.
          if (ws) loadListing(ws);
        }}
      />
    </Layout>
  );
}

export default DashboardsPage;
