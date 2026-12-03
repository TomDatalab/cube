import { useEffect, useMemo, useRef, useState } from 'react';
import { useHistory, useParams } from 'react-router-dom';
import {
  Empty, Input, Layout, Spin,
} from 'antd';
import type { DataNode } from 'antd/lib/tree';
import {
  FileUp, LayoutDashboard, Plus, SquareStack,
} from 'lucide-react';

import { Button as UiButton } from '@/components/ui/button';
import { EmptyState, notify } from '@/components/kit';

import { Tree } from '../../components';
import { Alert, CubeLoader } from '../../atoms';
import { usePlaygroundContext, useRbac } from '../../hooks';
import { NameDialog } from '../Admin/NameDialog';
import { PanelToggle } from '../Schema/PanelToggle';
import { ResizeHandle } from '../Schema/ResizeHandle';
import { useCollapsed } from '../Schema/useCollapsed';
import { useResizable } from '../Schema/useResizable';
import { DashboardEditor } from './DashboardEditor';
import './grid.css';
import {
  createDashboard, DashboardSummary, listDashboards, listWorkspaces, WorkspaceSummary,
} from './dashboards';
import { parseDashboardXml, readTextFile } from './xml';

const { Content, Sider } = Layout;

export const DASHBOARDS_PATH = '/explorer/dashboards';
// The Data Model tree's sizes.
const TREE_WIDTH = { initial: 300, min: 220, max: 560 };

type Listing = { dashboards: DashboardSummary[]; canWrite: boolean } | { error: string } | 'loading';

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

const when = (iso?: string) => (iso ? new Date(iso).toLocaleString('en-GB', { dateStyle: 'short', timeStyle: 'short' }) : '');

// A tree row as the Data Model draws them: an icon, the name, a count.
function Title({
  icon, text, extra, kind,
}: { icon?: JSX.Element; text: string; extra?: string; kind: string }) {
  return (
    <span className="schema-tree-title" title={text} data-testid={`tree-${kind}`}>
      {icon ? <span className={`schema-tree-icon schema-tree-icon-${kind}`}>{icon}</span> : null}
      <span className="schema-tree-label">{text}</span>
      {extra ? <span className="schema-tree-column-type">{extra}</span> : null}
    </span>
  );
}

// The right panel for a workspace: its dashboards, each opening, and "New dashboard".
function DashboardList({
  workspace, listing, onOpen, onNew, onImport,
}: { workspace: WorkspaceSummary; listing: Listing | undefined; onOpen: (id: string) => void; onNew: () => void; onImport: () => void }) {
  if (!listing || listing === 'loading') return <CubeLoader />;
  if ('error' in listing) return <Alert type="error" message="Could not list the dashboards" description={listing.error} />;
  return (
    <div data-testid="dashboard-list" className="tw:flex tw:flex-col tw:gap-3">
      <div className="tw:flex tw:items-center tw:justify-between tw:gap-3">
        <h4 className="tw:m-0 tw:mr-auto tw:text-lg tw:font-medium">{`Dashboards of ${workspace.organizationName} / ${workspace.name} (${listing.dashboards.length})`}</h4>
        <UiButton
          disabled={!listing.canWrite}
          title={listing.canWrite ? undefined : 'Your role in this workspace reads dashboards only'}
          onClick={onNew}
          data-testid={`new-in-${workspace.id}`}
        >
          <Plus />
          New dashboard
        </UiButton>
        <UiButton variant="outline" disabled={!listing.canWrite} onClick={onImport} data-testid={`import-in-${workspace.id}`}>
          <FileUp />
          Import XML
        </UiButton>
      </div>
      {listing.dashboards.length === 0 ? (
        <EmptyState>{listing.canWrite ? 'No dashboards yet: a dashboard lays out visuals of this workspace\'s cubes' : 'No dashboards yet.'}</EmptyState>
      ) : (
        <ul className="tw:m-0 tw:list-none tw:divide-y tw:rounded-md tw:border tw:p-0">
          {listing.dashboards.map((d) => (
            <li key={d.id}>
              <button
                type="button"
                data-slot="dashboard-list-item"
                className="tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:justify-between tw:gap-3 tw:border-0 tw:bg-transparent tw:px-3 tw:py-2 tw:text-left tw:text-sm tw:text-foreground tw:hover:bg-accent"
                onClick={() => onOpen(d.id)}
              >
                <span className="tw:truncate">{d.name}</span>
                <span className="tw:text-muted-foreground">{d.updatedBy ? `updated ${when(d.updatedAt)} by ${d.updatedBy}` : ''}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

export function DashboardsPage() {
  const { session } = useRbac();
  const context = usePlaygroundContext();
  const basePath = (context?.basePath || '').replace(/\/$/, '');
  const history = useHistory();
  const { id } = useParams<{ id?: string }>();

  const [treeCollapsed, toggleTree] = useCollapsed('cubePlayground.dashboardsTreeCollapsed');
  const [treeWidth, setTreeWidth] = useResizable('cubePlayground.dashboardsTreeWidth', TREE_WIDTH.initial, TREE_WIDTH.min, TREE_WIDTH.max);
  const [workspaces, setWorkspaces] = useState<WorkspaceSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [expandedKeys, setExpandedKeys] = useState<string[]>([]);
  const [listings, setListings] = useState<Record<string, Listing>>({});
  const [search, setSearch] = useState('');
  const [selectedWs, setSelectedWs] = useState<string | null>(null);
  const [creatingIn, setCreatingIn] = useState<WorkspaceSummary | null>(null);
  const [importing, setImporting] = useState(false);
  const importInput = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!session) return undefined;
    let live = true;
    listWorkspaces(basePath).then(
      (ws) => {
        if (!live) return;
        setWorkspaces(ws);
        // One organization: its workspaces show at once.
        const orgs = [...new Set(ws.map((w) => w.organizationId))];
        if (orgs.length === 1) setExpandedKeys([`org:${orgs[0]}`]);
      },
      (e) => live && setError(e?.message || 'Could not list the workspaces')
    );
    return () => {
      live = false;
    };
  }, [basePath, session?.token]);

  const loadListing = (workspaceId: string) => {
    setListings((l) => ({ ...l, [workspaceId]: 'loading' }));
    return listDashboards(basePath, workspaceId).then(
      (r) => setListings((l) => ({ ...l, [workspaceId]: r })),
      (e) => setListings((l) => ({ ...l, [workspaceId]: { error: e?.message || 'Could not list the dashboards' } }))
    );
  };

  const term = search.trim().toLowerCase();
  const orgs = useMemo(() => byOrganization(workspaces ?? []).map((o) => ({
    ...o,
    workspaces: o.workspaces.filter((w) => !term || w.name.toLowerCase().includes(term) || o.name.toLowerCase().includes(term)),
  })).filter((o) => o.workspaces.length), [workspaces, term]);
  const wsById = useMemo(() => new Map((workspaces ?? []).map((w) => [w.id, w])), [workspaces]);

  const treeData: DataNode[] = orgs.map((o) => ({
    key: `org:${o.id}`,
    title: <Title kind="org" text={o.name} extra={`${o.workspaces.length}`} />,
    isLeaf: false,
    children: o.workspaces.map((w) => {
      const listing = listings[w.id];
      const dashboards = listing && listing !== 'loading' && 'dashboards' in listing ? listing.dashboards : null;
      return {
        key: `ws:${w.id}`,
        title: <Title kind="workspace" icon={<SquareStack />} text={w.name} extra={dashboards ? String(dashboards.length) : undefined} />,
        isLeaf: false,
        children: dashboards?.map((d) => ({
          key: `dash:${d.id}`,
          title: <Title kind="dashboard" icon={<LayoutDashboard />} text={d.name} />,
          isLeaf: true,
        })),
      };
    }),
  }));

  // The open dashboard's workspace is the selected one too.
  const selectedKey = id ? `dash:${id}` : (selectedWs ? `ws:${selectedWs}` : null);

  async function create(name: string) {
    if (!creatingIn) return;
    const d = await createDashboard(basePath, creatingIn.id, name);
    await loadListing(creatingIn.id);
    setExpandedKeys((k) => [...new Set([...k, `org:${creatingIn.organizationId}`, `ws:${creatingIn.id}`])]);
    history.push(`${DASHBOARDS_PATH}/${d.id}`);
  }

  // An exported XML as a new dashboard of the selected workspace.
  async function importInto(ws: WorkspaceSummary, file: File) {
    setImporting(true);
    try {
      const parsed = parseDashboardXml(await readTextFile(file));
      const d = await createDashboard(basePath, ws.id, parsed.name, { charts: parsed.charts, settings: parsed.settings });
      await loadListing(ws.id);
      setExpandedKeys((k) => [...new Set([...k, `org:${ws.organizationId}`, `ws:${ws.id}`])]);
      notify.success(`Imported "${parsed.name}" with ${parsed.charts.length} visual(s)`);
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
    return <EmptyState>Dashboards need RBAC: sign in to build them in your workspaces.</EmptyState>;
  }

  const renderTree = () => {
    if (error) return <Alert data-testid="dashboards-error" message="Error while loading the workspaces" description={error} type="error" />;
    if (!workspaces) return <CubeLoader />;
    if (!treeData.length) {
      return <Alert message="No workspace" description={term ? 'No workspace matches' : 'You are in no workspace yet'} type="warning" />;
    }
    return (
      <Tree
        treeData={treeData}
        expandedKeys={expandedKeys}
        onExpand={(keys: any) => setExpandedKeys(keys.map(String))}
        loadData={async (node: DataNode) => {
          const key = String(node.key);
          if (key.startsWith('ws:') && !listings[key.slice(3)]) await loadListing(key.slice(3));
        }}
        selectedKeys={selectedKey ? [selectedKey] : []}
        onSelect={(keys: any[]) => {
          const key = String(keys[0] ?? '');
          if (key.startsWith('dash:')) {
            history.push(`${DASHBOARDS_PATH}/${key.slice(5)}`);
          } else if (key.startsWith('ws:')) {
            const ws = key.slice(3);
            setSelectedWs(ws);
            if (!listings[ws]) loadListing(ws);
            if (id) history.push(DASHBOARDS_PATH);
          }
        }}
      />
    );
  };

  const selected = selectedWs ? wsById.get(selectedWs) : undefined;
  const selectedListing = selected ? listings[selected.id] : undefined;
  const canWriteSelected = Boolean(selectedListing && selectedListing !== 'loading' && 'canWrite' in selectedListing && selectedListing.canWrite);

  return (
    <Layout style={{ height: '100%' }} className="pg-plain-buttons" data-testid="dashboards-page">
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
            <PanelToggle collapsed onToggle={toggleTree} label="the dashboards tree" />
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
                onClick={() => selected && setCreatingIn(selected)}
                data-testid="new-dashboard"
              >
                <Plus />
                New dashboard
              </UiButton>
              <UiButton
                variant="outline"
                size="icon"
                disabled={!canWriteSelected || importing}
                aria-label="Import a dashboard from XML"
                title={selected ? 'Import a dashboard from XML' : 'Select a workspace first'}
                onClick={() => importInput.current?.click()}
                data-testid="import-dashboard"
              >
                <FileUp />
              </UiButton>

              <PanelToggle collapsed={false} onToggle={toggleTree} label="the dashboards tree" className="tw:ml-auto" />
            </div>
            {renderTree()}
            <ResizeHandle width={treeWidth} min={TREE_WIDTH.min} max={TREE_WIDTH.max} label="the dashboards tree" onResize={setTreeWidth} />
          </>
        )}
      </Sider>

      {id ? (
        <Content style={{ minHeight: 280, display: 'flex', flexDirection: 'column', overflow: 'hidden' }}>
          <DashboardEditor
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
              workspace={selected}
              listing={listings[selected.id]}
              onOpen={(d) => history.push(`${DASHBOARDS_PATH}/${d}`)}
              onNew={() => setCreatingIn(selected)}
              onImport={() => importInput.current?.click()}
            />
          ) : (
            <Empty style={{ marginTop: 50 }} description="Select a workspace to see its dashboards" />
          )}
        </Content>
      )}

      {/* Outside the tree, so a collapsed tree still imports from the list. */}
      <input
        ref={importInput}
        type="file"
        accept=".xml,application/xml,text/xml"
        className="tw:hidden"
        data-testid="import-file"
        onChange={(e) => {
          const file = e.target.files?.[0];
          if (file && selected) importInto(selected, file);
        }}
      />
      <NameDialog
        title={creatingIn ? `New dashboard in ${creatingIn.organizationName} / ${creatingIn.name}` : null}
        onSubmit={({ name }) => create(name)}
        onClose={() => setCreatingIn(null)}
      />
    </Layout>
  );
}

export default DashboardsPage;
