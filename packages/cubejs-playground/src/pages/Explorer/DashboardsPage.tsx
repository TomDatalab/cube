import { useEffect, useMemo, useState } from 'react';
import { useHistory, useParams } from 'react-router-dom';
import { ApartmentOutlined, AppstoreOutlined, LayoutOutlined, PlusOutlined, RightOutlined } from '@ant-design/icons';

import { Input } from '@/components/ui/input';
import { EmptyState, Field, FormDialog, notify, SearchInput, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { usePlaygroundContext, useRbac } from '../../hooks';
import { DashboardEditor } from './DashboardEditor';
import {
  createDashboard, DashboardSummary, listDashboards, listWorkspaces, WorkspaceSummary,
} from './dashboards';

export const DASHBOARDS_PATH = '/explorer/dashboards';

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

export function DashboardsPage() {
  const { session } = useRbac();
  const context = usePlaygroundContext();
  const basePath = (context?.basePath || '').replace(/\/$/, '');
  const history = useHistory();
  const { id } = useParams<{ id?: string }>();

  const [workspaces, setWorkspaces] = useState<WorkspaceSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Set<string>>(() => new Set());
  const [listings, setListings] = useState<Record<string, Listing>>({});
  const [search, setSearch] = useState('');
  const [creatingIn, setCreatingIn] = useState<WorkspaceSummary | null>(null);
  const [newName, setNewName] = useState('');
  const [creating, setCreating] = useState(false);

  useEffect(() => {
    if (!session) return undefined;
    let live = true;
    listWorkspaces(basePath).then(
      (ws) => {
        if (!live) return;
        setWorkspaces(ws);
        // One organization: its workspaces open at once.
        const orgs = new Set(ws.map((w) => w.organizationId));
        if (orgs.size === 1) setOpen(new Set(orgs));
      },
      (e) => live && setError(e?.message || 'Could not list the workspaces')
    );
    return () => {
      live = false;
    };
  }, [basePath, session?.token]);

  const loadListing = (workspaceId: string) => {
    setListings((l) => ({ ...l, [workspaceId]: 'loading' }));
    listDashboards(basePath, workspaceId).then(
      (r) => setListings((l) => ({ ...l, [workspaceId]: r })),
      (e) => setListings((l) => ({ ...l, [workspaceId]: { error: e?.message || 'Could not list the dashboards' } }))
    );
  };

  const toggle = (key: string, workspaceId?: string) => {
    const next = new Set(open);
    if (!next.delete(key)) {
      next.add(key);
      if (workspaceId && !listings[workspaceId]) loadListing(workspaceId);
    }
    setOpen(next);
  };

  const term = search.trim().toLowerCase();
  const orgs = useMemo(() => byOrganization(workspaces ?? []).map((o) => ({
    ...o,
    workspaces: o.workspaces.filter((w) => !term || w.name.toLowerCase().includes(term) || o.name.toLowerCase().includes(term)),
  })).filter((o) => o.workspaces.length), [workspaces, term]);

  async function create() {
    if (!creatingIn || !newName.trim()) return;
    setCreating(true);
    try {
      const d = await createDashboard(basePath, creatingIn.id, newName);
      loadListing(creatingIn.id);
      setOpen((s) => new Set(s).add(`ws:${creatingIn.id}`).add(creatingIn.organizationId));
      setCreatingIn(null);
      setNewName('');
      history.push(`${DASHBOARDS_PATH}/${d.id}`);
    } catch (e: any) {
      notify.error(e?.message || 'Could not create the dashboard');
    } finally {
      setCreating(false);
    }
  }

  if (!session) {
    return <EmptyState>Dashboards need RBAC: sign in to build them in your workspaces.</EmptyState>;
  }

  return (
    <div className="tw:flex tw:h-[calc(100vh-44px)] tw:text-foreground" data-testid="dashboards-page">
      <aside className="tw:flex tw:w-72 tw:flex-none tw:flex-col tw:border-r tw:border-border" aria-label="Dashboards">
        <div className="tw:flex tw:flex-col tw:gap-2 tw:border-b tw:border-border tw:p-3">
          <h1 className="tw:m-0 tw:text-lg tw:font-semibold">Dashboards</h1>
          <SearchInput value={search} onChange={setSearch} placeholder="Search workspaces" />
        </div>
        <div className="tw:flex-1 tw:overflow-y-auto tw:p-2 tw:text-sm" role="tree" aria-label="Organizations">
          {error ? <p className="tw:p-2 tw:text-destructive" role="alert">{error}</p> : null}
          {!workspaces && !error ? <EmptyState><Spinner className="tw:mx-auto" /></EmptyState> : null}
          {workspaces && !orgs.length ? <EmptyState>{term ? 'No workspace matches.' : 'You are in no workspace yet.'}</EmptyState> : null}
          {orgs.map((org) => {
            const orgOpen = open.has(org.id);
            return (
              <div key={org.id} role="treeitem" aria-expanded={orgOpen} aria-selected={false}>
                <button
                  type="button"
                  onClick={() => toggle(org.id)}
                  className="tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:px-2 tw:py-1 tw:text-left tw:hover:bg-accent"
                  data-testid={`org-${org.id}`}
                >
                  <RightOutlined className={cn('tw:text-[10px] tw:transition-transform', orgOpen && 'tw:rotate-90')} />
                  <ApartmentOutlined />
                  <span className="tw:truncate tw:font-medium">{org.name}</span>
                </button>
                {orgOpen ? org.workspaces.map((ws) => {
                  const key = `ws:${ws.id}`;
                  const listing = listings[ws.id];
                  const canWrite = listing && listing !== 'loading' && 'canWrite' in listing && listing.canWrite;
                  return (
                    <div key={ws.id} className="tw:ml-4" role="group">
                      <div className="tw:group tw:flex tw:items-center">
                        <button
                          type="button"
                          onClick={() => toggle(key, ws.id)}
                          className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:px-2 tw:py-1 tw:text-left tw:hover:bg-accent"
                          data-testid={`ws-${ws.id}`}
                        >
                          <RightOutlined className={cn('tw:text-[10px] tw:transition-transform', open.has(key) && 'tw:rotate-90')} />
                          <AppstoreOutlined />
                          <span className="tw:truncate">{ws.name}</span>
                        </button>
                        {canWrite ? (
                          <button
                            type="button"
                            title={`New dashboard in ${ws.name}`}
                            aria-label={`New dashboard in ${ws.name}`}
                            data-testid={`new-in-${ws.id}`}
                            onClick={() => {
                              setCreatingIn(ws);
                              setNewName('');
                            }}
                            className="tw:cursor-pointer tw:rounded tw:p-1 tw:text-muted-foreground tw:hover:bg-accent tw:hover:text-foreground"
                          >
                            <PlusOutlined />
                          </button>
                        ) : null}
                      </div>
                      {open.has(key) ? (
                        <div className="tw:ml-6">
                          {listing === 'loading' || !listing ? <div className="tw:px-2 tw:py-1"><Spinner /></div> : null}
                          {listing && listing !== 'loading' && 'error' in listing ? (
                            <p className="tw:px-2 tw:py-1 tw:text-xs tw:text-destructive">{listing.error}</p>
                          ) : null}
                          {listing && listing !== 'loading' && 'dashboards' in listing ? (
                            <>
                              {listing.dashboards.map((d) => (
                                <button
                                  key={d.id}
                                  type="button"
                                  onClick={() => history.push(`${DASHBOARDS_PATH}/${d.id}`)}
                                  aria-current={d.id === id ? 'page' : undefined}
                                  title={d.updatedBy ? `Updated ${when(d.updatedAt)} by ${d.updatedBy}` : undefined}
                                  data-testid={`dashboard-${d.id}`}
                                  className={cn(
                                    'tw:flex tw:w-full tw:cursor-pointer tw:items-center tw:gap-2 tw:rounded tw:px-2 tw:py-1 tw:text-left tw:hover:bg-accent',
                                    d.id === id && 'tw:bg-accent tw:font-medium'
                                  )}
                                >
                                  <LayoutOutlined />
                                  <span className="tw:truncate">{d.name}</span>
                                </button>
                              ))}
                              {!listing.dashboards.length ? (
                                <p className="tw:px-2 tw:py-1 tw:text-xs tw:text-muted-foreground">
                                  {listing.canWrite ? 'No dashboards yet: use + to create one.' : 'No dashboards yet.'}
                                </p>
                              ) : null}
                            </>
                          ) : null}
                        </div>
                      ) : null}
                    </div>
                  );
                }) : null}
              </div>
            );
          })}
        </div>
      </aside>

      <main className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col">
        {id ? (
          <DashboardEditor
            key={id}
            basePath={basePath}
            id={id}
            onSaved={(d) => loadListing(d.workspaceId)}
            onDeleted={() => {
              Object.keys(listings).forEach(loadListing);
              history.push(DASHBOARDS_PATH);
            }}
          />
        ) : (
          <EmptyState className="tw:mt-24">
            Open a workspace on the left to see its dashboards, or use + to create one.
          </EmptyState>
        )}
      </main>

      <FormDialog
        open={creatingIn != null}
        title="New dashboard"
        description={creatingIn ? `In ${creatingIn.organizationName} / ${creatingIn.name}` : undefined}
        onClose={() => setCreatingIn(null)}
        onOk={create}
        okText="Create"
        saving={creating}
        okDisabled={!newName.trim()}
      >
        <Field label="Name" htmlFor="new-dashboard-name">
          <Input
            id="new-dashboard-name"
            autoFocus
            value={newName}
            maxLength={200}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') create();
            }}
          />
        </Field>
      </FormDialog>
    </div>
  );
}

export default DashboardsPage;
