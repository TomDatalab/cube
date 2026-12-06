// The right panel before a workspace is picked: a search over every workspace's items and mini
// cards with what each organization holds (workspaces, items, folders).

import { CSSProperties, ReactNode, useMemo, useState } from 'react';
import {
  Building2, Clock, FolderClosed, Layers, Search, X,
} from 'lucide-react';

import { cn } from '@/lib/utils';

import { DASHBOARD_COLORS, readableColor } from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import type { DashboardSummary, WorkspaceSummary } from './dashboards';
import type { ObjectKind } from './objectKinds';
import {
  overviewStats, overviewTotals, RECENT_DAYS, searchOverview, WorkspaceListing,
} from './overview';

/** "just now", "5 min ago", "3 h ago", "2 d ago". */
export function since(ms: number | null, now: number): string {
  if (ms == null) return '—';
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return `${Math.floor(s / 86400)} d ago`;
}

const count = (n: number | null, noun: string, plural = `${noun}s`) => (n == null ? '…' : `${n} ${n === 1 ? noun : plural}`);

// A color as a soft tint behind its icon, and as the card's glow.
export const tint = (color: string): CSSProperties => ({ color, backgroundColor: `${color}1f` });

export function StatCard({
  icon, label, value, hint, color, testId,
}: { icon: ReactNode; label: string; value: ReactNode; hint?: ReactNode; color: string; testId: string }) {
  return (
    <div
      data-testid={testId}
      className="tw:group tw:relative tw:overflow-hidden tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:p-4 tw:shadow-sm tw:transition-all tw:duration-200 tw:hover:-translate-y-0.5 tw:hover:shadow-md"
    >
      <div
        aria-hidden
        className="tw:pointer-events-none tw:absolute tw:-right-8 tw:-top-8 tw:size-24 tw:rounded-full tw:opacity-60 tw:blur-2xl tw:transition-opacity tw:group-hover:opacity-90"
        style={{ backgroundColor: `${color}33` }}
      />
      <div className="tw:flex tw:items-center tw:gap-3">
        <span className="tw:flex tw:size-10 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl" style={tint(color)}>
          {icon}
        </span>
        <div className="tw:min-w-0">
          <div className="tw:text-xs tw:font-medium tw:uppercase tw:tracking-wide tw:text-muted-foreground">{label}</div>
          <div className="tw:text-2xl tw:font-semibold tw:leading-tight tw:tabular-nums">{value}</div>
        </div>
      </div>
      {hint ? <div className="tw:relative tw:mt-2 tw:truncate tw:text-xs tw:text-muted-foreground">{hint}</div> : null}
    </div>
  );
}

export function Chip({ children }: { children: ReactNode }) {
  return (
    <span className="tw:inline-flex tw:items-center tw:gap-1 tw:rounded-full tw:bg-muted tw:px-2 tw:py-0.5 tw:text-xs tw:text-muted-foreground tw:tabular-nums">
      {children}
    </span>
  );
}

export function ExplorerOverview({
  kind, workspaces, listings, error, onWorkspace, onItem,
}: {
  kind: ObjectKind;
  workspaces: WorkspaceSummary[] | null;
  // The loaded listings, by workspace id (the others are still coming or failed).
  listings: Record<string, WorkspaceListing | undefined>;
  error?: string | null;
  onWorkspace: (w: WorkspaceSummary) => void;
  onItem: (d: DashboardSummary) => void;
}) {
  const surface = useThemeColor('--pg-surface');
  const [BLUE, TEAL, AMBER, VIOLET, SKY] = useMemo(
    () => [DASHBOARD_COLORS.blue, DASHBOARD_COLORS.teal, DASHBOARD_COLORS.amber, DASHBOARD_COLORS.violet, DASHBOARD_COLORS.sky]
      .map((c) => readableColor(c, surface)),
    [surface],
  );
  const [query, setQuery] = useState('');
  const { Glyph } = kind;
  const [now] = useState(() => Date.now());
  const all = useMemo(() => workspaces ?? [], [workspaces]);
  const orgs = useMemo(() => overviewStats(all, listings), [all, listings]);
  const totals = useMemo(() => overviewTotals(orgs, listings, now), [orgs, listings, now]);
  const hits = useMemo(() => searchOverview(all, listings, query), [all, listings, query]);
  const searching = query.trim() !== '';
  const ACCENTS = [BLUE, TEAL, VIOLET, AMBER, SKY];

  return (
    <div className="tw:mx-auto tw:flex tw:max-w-6xl tw:flex-col tw:gap-6 tw:text-foreground" data-testid="explorer-overview">
      <section
        className="tw:relative tw:overflow-hidden tw:rounded-3xl tw:border tw:border-border tw:p-6 tw:shadow-sm"
        style={{ background: `linear-gradient(135deg, ${BLUE}1a 0%, ${TEAL}14 55%, transparent 100%)` }}
      >
        <div className="tw:flex tw:items-center tw:gap-3">
          <span className="tw:flex tw:size-11 tw:items-center tw:justify-center tw:rounded-2xl tw:bg-card tw:shadow-sm">
            <Glyph size={22} />
          </span>
          <div>
            <h2 className="tw:text-2xl tw:font-semibold">{kind.Plural}</h2>
            <p className="tw:text-sm tw:text-muted-foreground">
              {`Every ${kind.noun} you can reach, by organization and workspace. Pick a workspace on the left, or search.`}
            </p>
          </div>
        </div>
        <label className="tw:relative tw:mt-5 tw:block">
          <span className="tw:sr-only">{`Search ${kind.plural} and workspaces`}</span>
          <Search className="tw:pointer-events-none tw:absolute tw:left-4 tw:top-1/2 tw:size-4 tw:-translate-y-1/2 tw:text-muted-foreground" />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => e.key === 'Escape' && setQuery('')}
            placeholder={`Search ${kind.plural} and workspaces…`}
            data-testid="overview-search"
            className="tw:h-12 tw:w-full tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:pl-11 tw:pr-11 tw:text-sm tw:shadow-sm tw:outline-none tw:transition tw:placeholder:text-muted-foreground tw:focus:border-primary tw:focus:ring-4 tw:focus:ring-primary/15 tw:[&::-webkit-search-cancel-button]:hidden"
          />
          {searching ? (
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

      {searching ? (
        <section data-testid="overview-results">
          <h3 className="tw:mb-3 tw:text-sm tw:font-semibold tw:text-muted-foreground">
            {hits.length ? `${hits.length} result${hits.length === 1 ? '' : 's'}` : 'Nothing matches'}
            {totals.pending ? ` · still loading ${count(totals.pending, 'workspace')}` : ''}
          </h3>
          <div className="tw:grid tw:grid-cols-1 tw:gap-3 tw:sm:grid-cols-2 tw:xl:grid-cols-3">
            {hits.map((h) => (h.kind === 'workspace' ? (
              <button
                key={`ws:${h.workspace.id}`}
                type="button"
                onClick={() => onWorkspace(h.workspace)}
                className="tw:flex tw:items-center tw:gap-3 tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:p-3 tw:text-left tw:shadow-sm tw:transition-all tw:hover:-translate-y-0.5 tw:hover:border-primary/50 tw:hover:shadow-md"
              >
                <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl" style={tint(TEAL)}><Layers className="tw:size-4" /></span>
                <span className="tw:min-w-0">
                  <span className="tw:block tw:truncate tw:font-medium">{h.workspace.name}</span>
                  <span className="tw:block tw:truncate tw:text-xs tw:text-muted-foreground">{`Workspace · ${h.workspace.organizationName}`}</span>
                </span>
              </button>
            ) : (
              <button
                key={`item:${h.item.id}`}
                type="button"
                data-testid="overview-hit"
                onClick={() => onItem(h.item)}
                className="tw:flex tw:items-center tw:gap-3 tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:p-3 tw:text-left tw:shadow-sm tw:transition-all tw:hover:-translate-y-0.5 tw:hover:border-primary/50 tw:hover:shadow-md"
              >
                <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl tw:bg-muted"><Glyph size={18} /></span>
                <span className="tw:min-w-0">
                  <span className="tw:block tw:truncate tw:font-medium">{h.item.name}</span>
                  <span className="tw:block tw:truncate tw:text-xs tw:text-muted-foreground">
                    {[h.workspace.organizationName, h.workspace.name, h.folder].filter(Boolean).join(' / ')}
                  </span>
                </span>
              </button>
            )))}
          </div>
        </section>
      ) : (
        <>
          <section className="tw:grid tw:grid-cols-2 tw:gap-3 tw:md:grid-cols-3 tw:xl:grid-cols-5" aria-label="Totals">
            <StatCard testId="stat-organizations" icon={<Building2 className="tw:size-5" />} color={SKY} label="Organizations" value={workspaces ? totals.organizations : '…'} />
            <StatCard testId="stat-workspaces" icon={<Layers className="tw:size-5" />} color={TEAL} label="Workspaces" value={workspaces ? totals.workspaces : '…'} />
            <StatCard
              testId="stat-items"
              icon={<Glyph size={20} />}
              color={BLUE}
              label={kind.Plural}
              value={totals.items}
              hint={totals.pending ? `loading ${count(totals.pending, 'workspace')}…` : undefined}
            />
            <StatCard testId="stat-folders" icon={<FolderClosed className="tw:size-5" />} color={AMBER} label="Folders" value={totals.folders} />
            <StatCard testId="stat-recent" icon={<Clock className="tw:size-5" />} color={VIOLET} label="Updated" value={totals.recent} hint={`in the last ${RECENT_DAYS} days`} />
          </section>

          {orgs.map((o, i) => (
            <section key={o.id} data-testid="overview-org">
              <div className="tw:mb-3 tw:flex tw:flex-wrap tw:items-center tw:gap-2">
                <Building2 className="tw:size-4 tw:text-muted-foreground" />
                <h3 className="tw:text-base tw:font-semibold">{o.name}</h3>
                <Chip>{count(o.workspaces.length, 'workspace')}</Chip>
                <Chip>{count(o.items, kind.noun, kind.plural)}</Chip>
                <Chip>{count(o.folders, 'folder')}</Chip>
              </div>
              <div className="tw:grid tw:grid-cols-1 tw:gap-3 tw:sm:grid-cols-2 tw:xl:grid-cols-3">
                {o.workspaces.map((w, j) => {
                  const accent = ACCENTS[(i + j) % ACCENTS.length];
                  return (
                    <button
                      key={w.workspace.id}
                      type="button"
                      data-testid="overview-workspace"
                      onClick={() => onWorkspace(w.workspace)}
                      className={cn(
                        'tw:group tw:relative tw:overflow-hidden tw:rounded-2xl tw:border tw:border-border tw:bg-card tw:p-4 tw:text-left tw:shadow-sm',
                        'tw:transition-all tw:duration-200 tw:hover:-translate-y-0.5 tw:hover:border-primary/50 tw:hover:shadow-md',
                      )}
                    >
                      <span aria-hidden className="tw:absolute tw:inset-x-0 tw:top-0 tw:h-1" style={{ background: `linear-gradient(90deg, ${accent}, ${accent}55)` }} />
                      <div className="tw:flex tw:items-center tw:gap-3">
                        <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-xl" style={tint(accent)}>
                          <Layers className="tw:size-4" />
                        </span>
                        <div className="tw:min-w-0 tw:flex-1">
                          <div className="tw:truncate tw:font-medium">{w.workspace.name}</div>
                          <div className="tw:text-xs tw:text-muted-foreground">{`updated ${since(w.updatedAt, now)}`}</div>
                        </div>
                        <div className="tw:text-right">
                          <div className="tw:text-2xl tw:font-semibold tw:leading-none tw:tabular-nums">{w.items ?? '…'}</div>
                          <div className="tw:text-[11px] tw:text-muted-foreground">{kind.plural}</div>
                        </div>
                      </div>
                      <div className="tw:mt-3 tw:flex tw:flex-wrap tw:gap-1.5">
                        <Chip>
                          <FolderClosed className="tw:size-3" />
                          {count(w.folders, 'folder')}
                        </Chip>
                      </div>
                    </button>
                  );
                })}
              </div>
            </section>
          ))}
          {workspaces && !workspaces.length ? (
            <div className="tw:rounded-2xl tw:border tw:border-dashed tw:border-border tw:p-8 tw:text-center tw:text-sm tw:text-muted-foreground">
              No workspace yet: an organization&apos;s owner creates them in Administration.
            </div>
          ) : null}
        </>
      )}
    </div>
  );
}
