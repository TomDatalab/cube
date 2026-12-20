import {
  DragEvent as ReactDragEvent, useEffect, useMemo, useRef, useState,
} from 'react';
import { useHistory, useParams } from 'react-router-dom';
import {
  Empty, Input, Layout, Spin,
} from 'antd';
import type { DataNode } from 'antd/lib/tree';
import {
  ChevronRight, Download, FileText, FolderInput, FolderPlus, Globe, HardDrive, Lock, Pencil, ShieldCheck, SquareStack,
  Trash2, Upload,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import {
  Column, Confirm, DataTable, EmptyState, FormDialog, notify, SimpleSelect, Spinner,
} from '@/components/kit';

import { Tree } from '../../components';
import { Alert, CubeLoader } from '../../atoms';
import { usePlaygroundContext, useRbac } from '../../hooks';
import { NameDialog } from '../Admin/NameDialog';
import { PanelToggle } from '../Schema/PanelToggle';
import { ResizeHandle } from '../Schema/ResizeHandle';
import { useCollapsed } from '../Schema/useCollapsed';
import { useResizable } from '../Schema/useResizable';
import {
  deleteFolder, Folder, listWorkspaces, updateFolder, WorkspaceSummary,
} from '../Explorer/dashboards';
import { FolderGlyph } from '../Explorer/fileIcons';
import { FolderAccessDialog } from '../Explorer/FolderAccessDialog';
import { buildFolderTree, folderPaths, folderTrail, FolderNode } from '../Explorer/folderTree';
import {
  createStorageFolder, deleteFile, downloadFile, formatModified, formatSize, isRootFolder, isStorageOff, listFiles,
  listStorageFolders, rootHint, sortStorageRoots, STORAGE_PATH, StorageFile, updateFile, uploadFile,
} from './storageApi';
import { StorageOverview } from './StorageOverview';
import { useScope } from '../../hooks/scope';
import { scopeWorkspaces } from '../../shared/scope';

const { Content, Sider } = Layout;

const TREE_WIDTH = { initial: 300, min: 220, max: 560 };
const STORAGE_OFF = 'Storage is not configured (CUBE_STORAGE_ENDPOINT)';

type Listing = Folder[] | 'loading' | { error: string };
type Files = { folderId: string; files: StorageFile[] | 'loading' | { error: string } };
type InFolder = { workspace: WorkspaceSummary; folder: Folder };

const foldersOf = (l: Listing | undefined): Folder[] | null => (Array.isArray(l) ? l : null);

/** Workspaces by organization, both by name. */
function byOrganization(workspaces: WorkspaceSummary[]) {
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

/** A storage folder's icon: the roots say who reads them. */
function FolderIcon({ folder, size = 16 }: { folder: Folder; size?: number }) {
  if (isRootFolder(folder) && folder.name === 'public') return <Globe className="tw:text-primary" style={{ width: size, height: size }} aria-label="Public" />;
  if (isRootFolder(folder) && folder.name === 'private') return <Lock className="tw:text-muted-foreground" style={{ width: size, height: size }} aria-label="Private" />;
  return <FolderGlyph size={size} />;
}

// A tree row as the Data Model draws them: an icon, the name, a hint.
function Title({
  icon, text, extra, kind, nodeKey,
}: { icon?: JSX.Element; text: string; extra?: string; kind: string; nodeKey?: string }) {
  return (
    <span className="schema-tree-title" title={text} data-testid={`tree-${kind}`} data-node-key={nodeKey}>
      {icon ? <span className={`schema-tree-icon schema-tree-icon-${kind}`}>{icon}</span> : null}
      <span className="schema-tree-label">{text}</span>
      {extra ? <span className="schema-tree-column-type">{extra}</span> : null}
    </span>
  );
}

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
      description="Only an empty folder (no files, no subfolders) can be deleted; its rules are deleted with it."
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
      {error ? <p className="tw:m-0 tw:text-sm tw:text-destructive" data-testid="delete-folder-error">{error}</p> : <span />}
    </FormDialog>
  );
}

function MoveFileDialog({
  file, folders, from, onSubmit, onClose,
}: {
  file: StorageFile | null;
  folders: Folder[];
  from: string | null;
  onSubmit: (folderId: string) => Promise<unknown>;
  onClose: () => void;
}) {
  const [to, setTo] = useState<string | undefined>();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    setTo(undefined);
    setError(null);
  }, [file?.name]);
  const paths = useMemo(() => folderPaths(folders), [folders]);
  const options = folders
    .filter((f) => f.canWrite && f.id !== from)
    .map((f) => ({ value: f.id, label: paths.get(f.id) ?? f.name }))
    .sort((a, b) => String(a.label).localeCompare(String(b.label)));
  return (
    <FormDialog
      open={file != null}
      title={file ? `Move ${file.name}` : ''}
      onClose={onClose}
      okText="Move"
      saving={saving}
      okDisabled={!to}
      onOk={async () => {
        if (!to) return;
        setSaving(true);
        setError(null);
        try {
          await onSubmit(to);
          onClose();
        } catch (e: any) {
          setError(e?.message || 'Could not move the file');
        } finally {
          setSaving(false);
        }
      }}
    >
      <div className="tw:flex tw:flex-col tw:gap-2" data-testid="move-file-dialog">
        {options.length ? (
          <SimpleSelect value={to} options={options} placeholder="Folder" onChange={setTo} />
        ) : (
          <EmptyState className="tw:py-2">No other folder you can write to.</EmptyState>
        )}
        {error ? <p className="tw:m-0 tw:text-sm tw:text-destructive">{error}</p> : null}
      </div>
    </FormDialog>
  );
}

export function StoragePage() {
  const { session } = useRbac();
  const context = usePlaygroundContext();
  const basePath = (context?.basePath || '').replace(/\/$/, '');
  const history = useHistory();
  const { folderId } = useParams<{ folderId?: string }>();

  const [treeCollapsed, toggleTree] = useCollapsed('cubePlayground.storageTreeCollapsed');
  const [treeWidth, setTreeWidth] = useResizable('cubePlayground.storageTreeWidth', TREE_WIDTH.initial, TREE_WIDTH.min, TREE_WIDTH.max);
  const [allWorkspaces, setWorkspaces] = useState<WorkspaceSummary[] | null>(null);
  // Only what the top bar's scope shows: a workspace, or an organization.
  const scope = useScope(basePath);
  const workspaces = useMemo(
    () => allWorkspaces && scopeWorkspaces(allWorkspaces, scope),
    [allWorkspaces, scope.workspace, scope.organizationId], // eslint-disable-line react-hooks/exhaustive-deps
  );
  // One organization shown: its workspaces show at once.
  useEffect(() => {
    const orgs = [...new Set((workspaces ?? []).map((w) => w.organizationId))];
    if (orgs.length === 1) setExpandedKeys((k) => [...new Set([...k, `org:${orgs[0]}`])]);
  }, [workspaces]);
  const [error, setError] = useState<string | null>(null);
  const [expandedKeys, setExpandedKeys] = useState<string[]>([]);
  const [listings, setListings] = useState<Record<string, Listing>>({});
  const [search, setSearch] = useState('');
  const [files, setFiles] = useState<Files | null>(null);
  // Storage switched off on the server (503).
  const [storageOff, setStorageOff] = useState<string | null>(null);
  const [uploading, setUploading] = useState<{ done: number; total: number; current: string } | null>(null);
  const [dropping, setDropping] = useState(false);
  const [newFolderIn, setNewFolderIn] = useState<InFolder | null>(null);
  const [renamingFolder, setRenamingFolder] = useState<InFolder | null>(null);
  const [deletingFolder, setDeletingFolder] = useState<InFolder | null>(null);
  const [access, setAccess] = useState<InFolder | null>(null);
  const [renamingFile, setRenamingFile] = useState<StorageFile | null>(null);
  const [movingFile, setMovingFile] = useState<StorageFile | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const deepLinked = useRef<string | null>(null);

  const offOr = (e: any, fallback: string) => {
    if (isStorageOff(e)) setStorageOff(e?.message || STORAGE_OFF);
    return e?.message || fallback;
  };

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
    setListings((l) => ({ ...l, [workspaceId]: Array.isArray(l[workspaceId]) ? l[workspaceId] : 'loading' }));
    return listStorageFolders(basePath, workspaceId).then(
      (folders) => setListings((l) => ({ ...l, [workspaceId]: folders })),
      (e) => setListings((l) => ({ ...l, [workspaceId]: { error: offOr(e, 'Could not list the folders') } }))
    );
  };

  const wsById = useMemo(() => new Map((workspaces ?? []).map((w) => [w.id, w])), [workspaces]);

  // The selected folder (from the address) and its workspace, once a listing has it.
  const located = useMemo(() => {
    if (!folderId) return null;
    for (const [ws, l] of Object.entries(listings)) {
      const f = foldersOf(l)?.find((x) => x.id === folderId);
      const w = wsById.get(ws);
      if (f && w) return { workspace: w, folder: f, folders: foldersOf(l)! };
    }
    return null;
  }, [folderId, listings, wsById]);

  // A deep link: look for the folder in every workspace's listing.
  useEffect(() => {
    if (!folderId || !workspaces || located || deepLinked.current === folderId) return;
    deepLinked.current = folderId;
    workspaces.filter((w) => !listings[w.id]).forEach((w) => loadListing(w.id));
  }, [folderId, workspaces, located]);

  // Its row shows in the tree.
  useEffect(() => {
    if (!located) return;
    const trail = folderTrail(located.folders, located.folder.id);
    setExpandedKeys((k) => [...new Set([
      ...k, `org:${located.workspace.organizationId}`, `ws:${located.workspace.id}`,
      ...trail.slice(0, -1).map((f) => `folder:${f.id}`),
    ])]);
  }, [located?.folder.id]);

  const loadFiles = (id: string) => {
    setFiles((f) => (f?.folderId === id && Array.isArray(f.files) ? f : { folderId: id, files: 'loading' }));
    return listFiles(basePath, id).then(
      (list) => setFiles((f) => (f?.folderId === id || f == null ? { folderId: id, files: list } : f)),
      (e) => setFiles((f) => (f?.folderId === id || f == null ? { folderId: id, files: { error: offOr(e, 'Could not list the files') } } : f))
    );
  };

  useEffect(() => {
    if (folderId && session) loadFiles(folderId);
    else setFiles(null);
  }, [folderId, basePath, session?.token]);

  const term = search.trim().toLowerCase();
  const orgs = useMemo(() => byOrganization(workspaces ?? []).map((o) => ({
    ...o,
    workspaces: o.workspaces.filter((w) => !term || w.name.toLowerCase().includes(term) || o.name.toLowerCase().includes(term)),
  })).filter((o) => o.workspaces.length), [workspaces, term]);

  const toNodes = (items: FolderNode[]): DataNode[] => items.map((it) => {
    const key = `folder:${it.folder.id}`;
    const children = it.children.filter((c): c is FolderNode => c.kind === 'folder');
    return {
      key,
      title: <Title kind="folder" nodeKey={key} icon={<FolderIcon folder={it.folder} />} text={it.folder.name} extra={rootHint(it.folder)} />,
      isLeaf: children.length === 0,
      children: toNodes(children),
    };
  });

  const treeData: DataNode[] = orgs.map((o) => ({
    key: `org:${o.id}`,
    title: <Title kind="org" text={o.name} extra={`${o.workspaces.length}`} />,
    isLeaf: false,
    children: o.workspaces.map((w) => {
      const folders = foldersOf(listings[w.id]);
      const key = `ws:${w.id}`;
      const roots = folders
        ? sortStorageRoots(buildFolderTree(folders, []).filter((n): n is FolderNode => n.kind === 'folder').map((n) => ({ ...n, name: n.folder.name })))
        : null;
      return {
        key,
        title: <Title kind="workspace" nodeKey={key} icon={<SquareStack />} text={w.name} />,
        isLeaf: false,
        children: roots ? toNodes(roots) : undefined,
      };
    }),
  }));

  const select = (id: string | null) => history.push(id ? `${STORAGE_PATH}/${id}` : STORAGE_PATH);

  async function upload(list: File[]) {
    if (!located || !list.length) return;
    const target = located.folder;
    let failed = 0;
    for (let i = 0; i < list.length; i += 1) {
      const file = list[i];
      setUploading({ done: i, total: list.length, current: file.name });
      try {
        await uploadFile(basePath, target.id, file);
      } catch (e: any) {
        failed += 1;
        notify.error(`${file.name}: ${offOr(e, 'Could not upload the file')}`);
      }
    }
    setUploading(null);
    const sent = list.length - failed;
    if (sent) notify.success(list.length === 1 ? `${list[0].name} uploaded` : `${sent} of ${list.length} files uploaded`);
    await loadFiles(target.id);
  }

  if (!session) {
    return <EmptyState>Storage needs RBAC: sign in to keep files in your workspaces.</EmptyState>;
  }

  const renderTree = () => {
    if (error) return <Alert data-testid="storage-error" message="Error while loading the workspaces" description={error} type="error" />;
    if (!workspaces) return <CubeLoader />;
    if (!treeData.length) {
      return <Alert message="No workspace" description={term ? 'No workspace matches' : 'You are in no workspace yet'} type="warning" />;
    }
    return (
      <div className="dashboards-tree" data-testid="storage-tree">
        <Tree
          treeData={treeData}
          expandedKeys={expandedKeys}
          onExpand={(keys: any) => setExpandedKeys(keys.map(String))}
          loadData={async (node: DataNode) => {
            const key = String(node.key);
            if (key.startsWith('ws:') && !listings[key.slice(3)]) await loadListing(key.slice(3));
          }}
          selectedKeys={folderId ? [`folder:${folderId}`] : []}
          onSelect={(keys: any[], info: any) => {
            const key = String(keys[0] ?? info?.node?.key ?? '');
            if (key.startsWith('folder:')) {
              select(key.slice(7));
            } else if (key.startsWith('ws:') || key.startsWith('org:')) {
              // A workspace or organization row opens or closes; a workspace once its folders are in.
              const toggle = () => setExpandedKeys((k) => (k.includes(key) ? k.filter((x) => x !== key) : [...k, key]));
              if (key.startsWith('ws:') && !listings[key.slice(3)]) loadListing(key.slice(3)).then(toggle);
              else toggle();
              // An organization brings the overview back.
              if (key.startsWith('org:') && folderId) history.push(STORAGE_PATH);
            }
          }}
        />
      </div>
    );
  };

  const renderFiles = () => {
    if (storageOff) {
      return (
        <EmptyState className="tw:py-16">
          <div data-testid="storage-off" className="tw:flex tw:flex-col tw:items-center tw:gap-3">
            <HardDrive className="tw:size-10 tw:text-muted-foreground" aria-hidden />
            <span className="tw:text-base tw:font-medium tw:text-foreground">Storage is off</span>
            <span>{storageOff}</span>
          </div>
        </EmptyState>
      );
    }
    if (!folderId) return <StorageOverview basePath={basePath} workspaces={workspaces} onFolder={(id) => history.push(`${STORAGE_PATH}/${id}`)} />;
    if (!located) {
      const stillLoading = Object.values(listings).some((l) => l === 'loading');
      return stillLoading || !workspaces ? <CubeLoader /> : <Empty style={{ marginTop: 50 }} description="This folder is not there, or you cannot read it" />;
    }

    const { workspace, folder, folders } = located;
    const trail = folderTrail(folders, folder.id);
    const root = isRootFolder(folder);
    const list = files?.folderId === folder.id ? files.files : 'loading';
    const rows = Array.isArray(list) ? list : [];
    const canWrite = folder.canWrite;

    const columns: Column<StorageFile>[] = [
      {
        key: 'name',
        title: 'Name',
        dataIndex: 'name',
        render: (name: string) => (
          <span className="tw:flex tw:min-w-0 tw:items-center tw:gap-2">
            <FileText className="tw:size-4 tw:shrink-0 tw:text-muted-foreground" aria-hidden />
            <span className="tw:truncate" title={name} data-testid="file-name">{name}</span>
          </span>
        ),
      },
      {
        key: 'size', title: 'Size', dataIndex: 'size', width: 110, align: 'right', render: (s: number) => formatSize(s),
      },
      {
        key: 'modified', title: 'Modified', dataIndex: 'modified', width: 200, render: (m: string | null) => formatModified(m),
      },
      {
        key: 'actions',
        title: <span className="tw:sr-only">Actions</span>,
        width: 170,
        align: 'right',
        render: (_: unknown, f: StorageFile) => (
          <span className="tw:inline-flex tw:gap-1">
            <Button
              size="icon-sm"
              variant="ghost"
              aria-label={`Download ${f.name}`}
              title="Download"
              data-testid="file-download"
              onClick={() => downloadFile(basePath, folder.id, f.name).catch((e) => notify.error(offOr(e, 'Could not download the file')))}
            >
              <Download />
            </Button>
            {canWrite ? (
              <>
                <Button size="icon-sm" variant="ghost" aria-label={`Rename ${f.name}`} title="Rename" onClick={() => setRenamingFile(f)}>
                  <Pencil />
                </Button>
                <Button size="icon-sm" variant="ghost" aria-label={`Move ${f.name}`} title="Move" onClick={() => setMovingFile(f)}>
                  <FolderInput />
                </Button>
                <Confirm
                  title={`Delete ${f.name}? It cannot be undone.`}
                  okText="Delete"
                  onConfirm={async () => {
                    try {
                      await deleteFile(basePath, folder.id, f.name);
                      notify.success(`${f.name} deleted`);
                    } catch (e: any) {
                      notify.error(offOr(e, 'Could not delete the file'));
                    }
                    await loadFiles(folder.id);
                  }}
                >
                  <Button size="icon-sm" variant="ghost" className="tw:text-destructive" aria-label={`Delete ${f.name}`} title="Delete">
                    <Trash2 />
                  </Button>
                </Confirm>
              </>
            ) : null}
          </span>
        ),
      },
    ];

    const acceptsDrop = (e: ReactDragEvent) => canWrite && !uploading && Array.from(e.dataTransfer?.types ?? []).includes('Files');

    return (
      <div
        className={`tw:flex tw:min-h-full tw:flex-col tw:gap-3 tw:rounded-md ${dropping ? 'tw:bg-primary/10 tw:outline-2 tw:outline-dashed tw:outline-primary' : ''}`}
        data-testid="storage-files"
        onDragOver={(e) => {
          if (!acceptsDrop(e)) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = 'copy';
          if (!dropping) setDropping(true);
        }}
        onDragLeave={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setDropping(false);
        }}
        onDrop={(e) => {
          if (!canWrite) return;
          e.preventDefault();
          setDropping(false);
          if (!uploading) upload(Array.from(e.dataTransfer.files ?? []));
        }}
      >
        <nav aria-label="Folder" data-testid="storage-breadcrumb" className="tw:flex tw:flex-wrap tw:items-center tw:gap-1 tw:text-sm">
          <span className="tw:text-muted-foreground">{workspace.organizationName || workspace.organizationId}</span>
          <ChevronRight className="tw:size-3.5 tw:text-muted-foreground" aria-hidden />
          <span className="tw:text-muted-foreground">{workspace.name}</span>
          {trail.map((f, i) => (
            <span key={f.id} className="tw:flex tw:items-center tw:gap-1">
              <ChevronRight className="tw:size-3.5 tw:text-muted-foreground" aria-hidden />
              {i === trail.length - 1 ? (
                <span className="tw:flex tw:items-center tw:gap-1 tw:font-medium">
                  <FolderIcon folder={f} size={14} />
                  {f.name}
                </span>
              ) : (
                <Button variant="link" size="xs" className="tw:h-auto tw:px-0" onClick={() => select(f.id)}>
                  <FolderIcon folder={f} size={14} />
                  {f.name}
                </Button>
              )}
            </span>
          ))}
        </nav>

        <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2">
          <h4 className="tw:m-0 tw:mr-auto tw:flex tw:items-center tw:gap-2 tw:text-lg tw:font-medium">
            {folder.name}
            {rootHint(folder) ? <span className="tw:text-sm tw:font-normal tw:text-muted-foreground">{`(${rootHint(folder)})`}</span> : null}
            {folder.restricted ? <Lock className="tw:size-3.5 tw:text-muted-foreground" aria-label="Restricted access" /> : null}
          </h4>
          {canWrite ? (
            <>
              <Button size="sm" disabled={Boolean(uploading)} onClick={() => fileInput.current?.click()} data-testid="storage-upload">
                {uploading ? <Spinner className="tw:text-current" /> : <Upload />}
                Upload
              </Button>
              <Button size="sm" variant="outline" onClick={() => setNewFolderIn({ workspace, folder })} data-testid="storage-new-folder">
                <FolderPlus />
                New folder
              </Button>
              {!root ? (
                <Button size="sm" variant="outline" onClick={() => setRenamingFolder({ workspace, folder })} data-testid="storage-rename-folder">
                  <Pencil />
                  Rename folder
                </Button>
              ) : null}
            </>
          ) : null}
          {folder.canManage ? (
            <>
              {!root ? (
                <Button
                  size="sm"
                  variant="outline"
                  className="tw:text-destructive"
                  onClick={() => setDeletingFolder({ workspace, folder })}
                  data-testid="storage-delete-folder"
                >
                  <Trash2 />
                  Delete folder
                </Button>
              ) : null}
              <Button size="sm" variant="outline" onClick={() => setAccess({ workspace, folder })} data-testid="storage-access">
                <ShieldCheck />
                Access…
              </Button>
            </>
          ) : null}
        </div>

        {uploading ? (
          <div className="tw:flex tw:items-center tw:gap-2 tw:text-sm tw:text-muted-foreground" data-testid="storage-uploading" role="status">
            <Spinner />
            {`Uploading ${uploading.current} (${uploading.done + 1} of ${uploading.total})…`}
          </div>
        ) : null}

        {!Array.isArray(list) && list !== 'loading' ? (
          <Alert type="error" message="Could not list the files" description={list.error} />
        ) : (
          <DataTable
            rows={rows}
            rowKey="name"
            columns={columns}
            loading={list === 'loading'}
            emptyText={canWrite ? 'No files yet: upload some, or drop them here.' : 'No files.'}
          />
        )}
        {canWrite && rows.length ? (
          <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">Drop files here to upload them into this folder.</p>
        ) : null}
      </div>
    );
  };

  const selectedFolders = located?.folders ?? [];

  return (
    <Layout style={{ height: 'calc(100vh - 44px)', overflow: 'hidden' }} className="pg-plain-buttons" data-testid="storage-page">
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
            <PanelToggle collapsed onToggle={toggleTree} label="the storage tree" />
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
              <PanelToggle collapsed={false} onToggle={toggleTree} label="the storage tree" className="tw:ml-auto" />
            </div>
            {renderTree()}
            <ResizeHandle width={treeWidth} min={TREE_WIDTH.min} max={TREE_WIDTH.max} label="the storage tree" onResize={setTreeWidth} />
          </>
        )}
      </Sider>

      <Content style={{ minHeight: 280, padding: 24, overflow: 'auto' }}>
        {renderFiles()}
      </Content>

      <input
        ref={fileInput}
        type="file"
        multiple
        className="tw:hidden"
        data-testid="storage-file-input"
        onChange={(e) => {
          const list = Array.from(e.target.files ?? []);
          e.target.value = '';
          upload(list);
        }}
      />
      <NameDialog
        title={newFolderIn ? `New folder in ${folderPaths(selectedFolders).get(newFolderIn.folder.id) ?? newFolderIn.folder.name}` : null}
        onSubmit={async ({ name }) => {
          if (!newFolderIn) return;
          const f = await createStorageFolder(basePath, newFolderIn.workspace.id, name, newFolderIn.folder.id);
          notify.success(`${f.name} created`);
          await loadListing(newFolderIn.workspace.id);
          setExpandedKeys((k) => [...new Set([...k, `folder:${newFolderIn.folder.id}`])]);
        }}
        onClose={() => setNewFolderIn(null)}
      />
      <NameDialog
        title={renamingFolder ? `Rename the folder ${renamingFolder.folder.name}` : null}
        initialName={renamingFolder?.folder.name}
        onSubmit={async ({ name }) => {
          if (!renamingFolder) return;
          await updateFolder(basePath, renamingFolder.folder.id, { name });
          await loadListing(renamingFolder.workspace.id);
        }}
        onClose={() => setRenamingFolder(null)}
      />
      <DeleteFolderDialog
        folder={deletingFolder?.folder ?? null}
        onSubmit={async () => {
          if (!deletingFolder) return;
          await deleteFolder(basePath, deletingFolder.folder.id);
          notify.success(`${deletingFolder.folder.name} deleted`);
          // Back to the folder above it.
          select(deletingFolder.folder.parentId);
          await loadListing(deletingFolder.workspace.id);
        }}
        onClose={() => setDeletingFolder(null)}
      />
      <NameDialog
        title={renamingFile ? `Rename ${renamingFile.name}` : null}
        initialName={renamingFile?.name}
        onSubmit={async ({ name }) => {
          if (!renamingFile || !located) return;
          await updateFile(basePath, located.folder.id, renamingFile.name, { name });
          notify.success(`${renamingFile.name} renamed`);
          await loadFiles(located.folder.id);
        }}
        onClose={() => setRenamingFile(null)}
      />
      <MoveFileDialog
        file={movingFile}
        folders={selectedFolders}
        from={located?.folder.id ?? null}
        onSubmit={async (to) => {
          if (!movingFile || !located) return;
          await updateFile(basePath, located.folder.id, movingFile.name, { folderId: to });
          notify.success(`${movingFile.name} moved`);
          await loadFiles(located.folder.id);
        }}
        onClose={() => setMovingFile(null)}
      />
      <FolderAccessDialog
        basePath={basePath}
        target={access}
        permissions={['read_files', 'write_files', 'manage']}
        permissionsLabel="Read files, Write files and Manage"
        openText={access && isRootFolder(access.folder) && access.folder.name === 'public'
          ? 'Open: everyone who views the organization reads this folder; these rules add access.'
          : 'Open: everyone who reads the workspace\'s files reads this folder; these rules add access.'}
        onClose={() => {
          const ws = access?.workspace.id;
          setAccess(null);
          if (ws) loadListing(ws);
        }}
      />
    </Layout>
  );
}

export default StoragePage;
