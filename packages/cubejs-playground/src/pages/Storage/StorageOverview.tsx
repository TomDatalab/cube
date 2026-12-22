// The Files page before a folder is picked: a search over every readable file and mini cards with
// what each organization's workspaces keep (files, size, folders).

import { useEffect, useMemo, useState } from 'react';
import {
  Activity, Building2, FileText, FolderClosed, HardDrive, Layers, Search, X,
} from 'lucide-react';

import { cn } from '@/lib/utils';

import { DASHBOARD_COLORS, readableColor } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import type { WorkspaceSummary } from '../Explorer/dashboards';
import {
  Chip, since, StatCard, tint,
} from '../Explorer/ExplorerOverview';
import {
  fetchStorageOverview, formatSize, StorageMatch, StorageOverview as Overview,
} from './storageApi';
import { RECENT_DAYS, storageOrganizations, storageTotals } from './storageOverview';

const SEARCH_DELAY_MS = 250;
const plural = (n: number, noun: string) => `${n} ${noun}${n === 1 ? '' : 's'}`;

export function StorageOverview({
  basePath, workspaces, onFolder,
}: {
  basePath: string;
  workspaces: WorkspaceSummary[] | null;
  // Opens a folder (a workspace's card opens its public one).
  onFolder: (folderId: string) => void;
}) {
  const surface = useThemeColor('--pg-surface');
  const [BLUE, TEAL, AMBER, VIOLET, SKY] = useMemo(
    () => [DASHBOARD_COLORS.blue, DASHBOARD_COLORS.teal, DASHBOARD_COLORS.amber, DASHBOARD_COLORS.violet, DASHBOARD_COLORS.sky]
      .map((c) => readableColor(c, surface)),
    [surface],
  );
  const [overview, setOverview] = useState<Overview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [matches, setMatches] = useState<{ q: string; matches: StorageMatch[] } | null>(null);
  const [now] = useState(() => Date.now());
  const term = query.trim();

  useEffect(() => {
    let live = true;
    fetchStorageOverview(basePath).then(
      (o) => live && setOverview(o),
      (e) => live && setError(e?.message || 'Could not read the storage'),
    );
    return () => {
      live = false;
    };
  }, [basePath]);

  // The file search asks the server, a moment after the typing stops.
  useEffect(() => {
    if (!term) return undefined;
    let live = true;
    const timer = setTimeout(() => {
      fetchStorageOverview(basePath, term).then(
        (o) => live && setMatches({ q: term, matches: o.matches }),
        (e) => live && setError(e?.message || 'Could not search the files'),
      );
    }, SEARCH_DELAY_MS);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [basePath, term]);

  const wsById = useMemo(() => new Map((workspaces ?? []).map((w) => [w.id, w])), [workspaces]);
  const orgs = useMemo(() => storageOrganizations(workspaces ?? [], overview?.workspaces ?? []), [workspaces, overview]);
  const totals = useMemo(() => storageTotals(orgs, now), [orgs, now]);
  const workspaceHits = useMemo(() => {
    const t = term.toLowerCase();
    return t ? orgs.flatMap((o) => o.workspaces).filter((w) => w.workspace.name.toLowerCase().includes(t) || w.workspace.organizationName.toLowerCase().includes(t)) : [];
  }, [orgs, term]);
  const fileHits = matches && matches.q === term ? matches.matches : null;
  const loading = !overview && !error;
  const ACCENTS = [TEAL, BLUE, VIOLET, AMBER, SKY];
  const card = 'tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:text-left tw:shadow-sm tw:transition-all tw:duration-200 tw:hover:-translate-y-0.5 tw:hover:border-primary/50 tw:hover:shadow-md';

  return (
    <div className="tw:mx-auto tw:flex tw:max-w-6xl tw:flex-col tw:gap-6 tw:text-foreground" data-testid="storage-overview">
      <section
        className="tw:relative tw:overflow-hidden tw:rounded-3xl tw:border tw:border-border tw:p-6 tw:shadow-sm"
        style={{ background: `linear-gradient(135deg, ${TEAL}1a 0%, ${BLUE}14 55%, transparent 100%)` }}
      >
        <div className="tw:flex tw:items-center tw:gap-3">
          <span className="tw:flex tw:size-11 tw:items-center tw:justify-center tw:rounded-2xl tw:bg-card tw:shadow-sm" style={{ color: TEAL }}>
            <HardDrive className="tw:size-5" />
          </span>
          <div>
            <h2 className="tw:text-2xl tw:font-semibold">Files</h2>
            <p className="tw:text-sm tw:text-muted-foreground">
              Every file you can read, by organization and workspace. Pick a folder on the left, or search.
            </p>
          </div>
        </div>
        <label className="tw:relative tw:mt-5 tw:block">
          <span className="tw:sr-only">Search files and workspaces</span>
          <Search className="tw:pointer-events-none tw:absolute tw:left-4 tw:top-1/2 tw:size-4 tw:-translate-y-1/2 tw:text-muted-foreground" />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setQuery('')}
            placeholder="Search files and workspaces…"
            data-testid="storage-overview-search"
            className="tw:h-12 tw:w-full tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:pl-11 tw:pr-11 tw:text-sm tw:shadow-sm tw:outline-none tw:transition tw:placeholder:text-muted-foreground tw:focus:border-primary tw:focus:ring-4 tw:focus:ring-primary/15 tw:[&::-webkit-search-cancel-button]:hidden"
          />
          {term ? (
            <button
              type="button"
              aria-label="Clear the search"
              onClick={() => setQuery('')}
              className="tw:absolute tw:right-3 tw:top-1/2 tw:flex tw:size-7 tw:-translate-y-1/2 tw:items-center tw:justify-center tw:rounded-full tw:text-muted-foreground tw:hover:bg-muted"
            >
              <X className="tw:size-4" />
            </button>
          ) : null}
        </label>
      </section>

      {error ? <div className="tw:rounded-2xl tw:border tw:border-destructive/40 tw:bg-destructive/10 tw:p-4 tw:text-sm tw:text-destructive">{error}</div> : null}

      {term ? (
        <section data-testid="storage-overview-results">
          <h3 className="tw:mb-3 tw:text-sm tw:font-semibold tw:text-muted-foreground">
            {fileHits == null ? 'Searching…' : `${plural(fileHits.length + workspaceHits.length, 'result')}${fileHits.length >= 100 ? ' (the first 100 files)' : ''}`}
          </h3>
          <div className="tw:grid tw:grid-cols-1 tw:gap-3 tw:sm:grid-cols-2 tw:xl:grid-cols-3">
            {workspaceHits.map((w) => (
              <button key={`ws:${w.id}`} type="button" disabled={!w.rootId} onClick={() => w.rootId && onFolder(w.rootId)} className={cn(card, 'tw:flex tw:items-center tw:gap-3 tw:p-3')}>
                <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl" style={tint(TEAL)}><Layers className="tw:size-4" /></span>
                <span className="tw:min-w-0">
                  <span className="tw:block tw:truncate tw:font-medium">{w.workspace.name}</span>
                  <span className="tw:block tw:truncate tw:text-xs tw:text-muted-foreground">{`Workspace · ${w.workspace.organizationName} · ${plural(w.files, 'file')}`}</span>
                </span>
              </button>
            ))}
            {(fileHits ?? []).map((m) => {
              const ws = wsById.get(m.workspaceId);
              return (
                <button key={`${m.folderId}/${m.name}`} type="button" data-testid="storage-overview-hit" onClick={() => onFolder(m.folderId)} className={cn(card, 'tw:flex tw:items-center tw:gap-3 tw:p-3')}>
                  <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl" style={tint(BLUE)}><FileText className="tw:size-4" /></span>
                  <span className="tw:min-w-0 tw:flex-1">
                    <span className="tw:block tw:truncate tw:font-medium">{m.name}</span>
                    <span className="tw:block tw:truncate tw:text-xs tw:text-muted-foreground">
                      {[ws?.organizationName, ws?.name, m.path].filter(Boolean).join(' / ')}
                    </span>
                  </span>
                  <span className="tw:shrink-0 tw:text-xs tw:text-muted-foreground tw:tabular-nums">{formatSize(m.size)}</span>
                </button>
              );
            })}
          </div>
        </section>
      ) : (
        <>
          <section className="tw:grid tw:grid-cols-2 tw:gap-3 tw:md:grid-cols-3 tw:xl:grid-cols-6" aria-label="Totals">
            <StatCard testId="storage-stat-organizations" icon={<Building2 className="tw:size-5" />} color={SKY} label="Organizations" value={loading ? '…' : totals.organizations} />
            <StatCard testId="storage-stat-workspaces" icon={<Layers className="tw:size-5" />} color={TEAL} label="Workspaces" value={loading ? '…' : totals.workspaces} />
            <StatCard testId="storage-stat-files" icon={<FileText className="tw:size-5" />} color={BLUE} label="Files" value={loading ? '…' : totals.files} />
            <StatCard testId="storage-stat-size" icon={<HardDrive className="tw:size-5" />} color={VIOLET} label="Total size" value={loading ? '…' : formatSize(totals.bytes)} />
            <StatCard testId="storage-stat-folders" icon={<FolderClosed className="tw:size-5" />} color={AMBER} label="Folders" value={loading ? '…' : totals.folders} />
            <StatCard
              testId="storage-stat-active"
              icon={<Activity className="tw:size-5" />}
              color={TEAL}
              label="Active"
              value={loading ? '…' : totals.active}
              hint={`workspaces changed in ${RECENT_DAYS} days`}
            />
          </section>

          {orgs.map((o, i) => (
            <section key={o.id} data-testid="storage-overview-org">
              <div className="tw:mb-3 tw:flex tw:flex-wrap tw:items-center tw:gap-2">
                <Building2 className="tw:size-4 tw:text-muted-foreground" />
                <h3 className="tw:text-base tw:font-semibold">{o.name}</h3>
                <Chip>{plural(o.workspaces.length, 'workspace')}</Chip>
                <Chip>{plural(o.files, 'file')}</Chip>
                <Chip>{formatSize(o.bytes)}</Chip>
              </div>
              <div className="tw:grid tw:grid-cols-1 tw:gap-3 tw:sm:grid-cols-2 tw:xl:grid-cols-3">
                {o.workspaces.map((w, j) => {
                  const accent = ACCENTS[(i + j) % ACCENTS.length];
                  const share = o.bytes ? Math.max(2, Math.round((w.bytes / o.bytes) * 100)) : 0;
                  return (
                    <button
                      key={w.id}
                      type="button"
                      data-testid="storage-overview-workspace"
                      disabled={!w.rootId}
                      onClick={() => w.rootId && onFolder(w.rootId)}
                      className={cn(card, 'tw:group tw:relative tw:overflow-hidden tw:p-4')}
                    >
                      <span aria-hidden className="tw:absolute tw:inset-x-0 tw:top-0 tw:h-1" style={{ background: `linear-gradient(90deg, ${accent}, ${accent}55)` }} />
                      <div className="tw:flex tw:items-center tw:gap-3">
                        <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl" style={tint(accent)}>
                          <Layers className="tw:size-4" />
                        </span>
                        <div className="tw:min-w-0 tw:flex-1">
                          <div className="tw:truncate tw:font-medium">{w.workspace.name}</div>
                          <div className="tw:text-xs tw:text-muted-foreground">{w.modifiedMs ? `updated ${since(w.modifiedMs, now)}` : 'no files yet'}</div>
                        </div>
                        <div className="tw:text-right">
                          <div className="tw:text-2xl tw:font-semibold tw:leading-none tw:tabular-nums">{w.files}</div>
                          <div className="tw:text-[11px] tw:text-muted-foreground">files</div>
                        </div>
                      </div>
                      <div className="tw:mt-3 tw:h-1.5 tw:w-full tw:overflow-hidden tw:rounded-full tw:bg-muted" title={`${share}% of ${o.name}'s files by size`}>
                        <div className="tw:h-full tw:rounded-full tw:transition-[width] tw:duration-700" style={{ width: `${share}%`, background: `linear-gradient(90deg, ${accent}88, ${accent})` }} />
                      </div>
                      <div className="tw:mt-3 tw:flex tw:flex-wrap tw:gap-1.5">
                        <Chip>
                          <HardDrive className="tw:size-3" />
                          {formatSize(w.bytes)}
                        </Chip>
                        <Chip>
                          <FolderClosed className="tw:size-3" />
                          {plural(w.folders, 'folder')}
                        </Chip>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          ))}
          {overview && !orgs.length ? (
            <div className="tw:rounded-2xl tw:border tw:border-dashed tw:border-border tw:p-8 tw:text-center tw:text-sm tw:text-muted-foreground">
              No folder to show yet: each workspace gets its public and private folders when it is created.
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}
