// The SQL runner of the connections, in the Data Explorer
// (`/explorer/playground/sql/:connection`): any connection of the user's
// organization, the user's saved statements on it (saved as they are written),
// the tables the user may read with their columns, a SELECT editor and its
// rows. The server applies the user's RBAC (row filters, blocked columns) to
// every table the statement reads.

import {
  KeyboardEvent as ReactKeyboardEvent, PointerEvent as ReactPointerEvent, useCallback, useEffect, useMemo, useState,
} from 'react';
import { Link, Redirect, useHistory, useParams } from 'react-router-dom';
import {
  ArrowLeft, Check, ChevronDown, ChevronRight, Database, FileCode, Lock, Pencil, Play, Plus,
  ShieldCheck, Table2, Trash2,
} from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Table, TableBody, TableCell, TableHead, TableHeader, TableRow,
} from '@/components/ui/table';

import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from '@/components/ui/select';

import { SqlEditor } from './SqlEditor';
import { connectorLook } from '../../shared/connector-logo';
import { usePlaygroundContext } from '../../hooks/app-context';
import { useWorkspace } from '../../hooks/workspace';
import {
  cellText, createSqlQuery, deleteSqlQuery, fetchSqlConnections, fetchSqlTables, listSqlQueries,
  runSql, toConfirm, SavedSqlQuery, SqlConnections, SqlResult, SqlTable, SqlTables, sqlRunnerPath, starterSql,
  updateSqlQuery,
} from './sqlRunner';
import { SavedQueries, SavedState } from './savedQueries';

const PLAYGROUND = '/explorer/playground';
// The connection last open, where /explorer/playground/sql leads.
const LAST_CONNECTION_KEY = 'cubePlayground.sqlRunner.lastConnection';
// The width of the side panel, as the user dragged it.
const PANEL_WIDTH_KEY = 'cubePlayground.sqlRunner.panelWidth';
export const PANEL_WIDTH = { min: 200, max: 640, default: 288 };

export function clampWidth(width: number): number {
  if (!Number.isFinite(width)) {
    return PANEL_WIDTH.default;
  }
  return Math.round(Math.min(PANEL_WIDTH.max, Math.max(PANEL_WIDTH.min, width)));
}

function readWidth(): number {
  try {
    const saved = Number(window.localStorage.getItem(PANEL_WIDTH_KEY));
    return saved ? clampWidth(saved) : PANEL_WIDTH.default;
  } catch {
    return PANEL_WIDTH.default;
  }
}

// The connector's logo, or a generic database icon; its name as the tooltip.
function ConnectorIcon({ type, className = 'tw:size-4' }: { type?: string | null; className?: string }) {
  const look = connectorLook(type);
  const title = look?.title ?? type ?? 'Database';
  return look?.logo ? (
    <img src={look.logo} alt={title} title={title} className={`${className} tw:shrink-0 tw:object-contain`} />
  ) : (
    <Database className={`${className} tw:shrink-0`} aria-label={title} />
  );
}

// The side panel's width, changed by dragging its edge (or the arrow keys on
// it); a double click puts it back.
function useResizable(): [number, (e: ReactPointerEvent) => void, (e: ReactKeyboardEvent) => void, () => void] {
  const [width, setWidth] = useState(readWidth);
  const save = (next: number) => {
    setWidth(next);
    try {
      window.localStorage.setItem(PANEL_WIDTH_KEY, String(next));
    } catch {
      // storage blocked: the width lasts until the page reloads
    }
  };
  const onPointerDown = (e: ReactPointerEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = width;
    const move = (ev: PointerEvent) => setWidth(clampWidth(startWidth + ev.clientX - startX));
    const up = (ev: PointerEvent) => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
      document.body.style.removeProperty('cursor');
      document.body.style.removeProperty('user-select');
      save(clampWidth(startWidth + ev.clientX - startX));
    };
    document.body.style.cursor = 'col-resize';
    document.body.style.userSelect = 'none';
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
  };
  const onKeyDown = (e: ReactKeyboardEvent) => {
    const step = e.shiftKey ? 64 : 16;
    if (e.key === 'ArrowLeft') {
      e.preventDefault();
      save(clampWidth(width - step));
    } else if (e.key === 'ArrowRight') {
      e.preventDefault();
      save(clampWidth(width + step));
    }
  };
  return [width, onPointerDown, onKeyDown, () => save(PANEL_WIDTH.default)];
}

function localStore(): Storage | null {
  try {
    return window.localStorage;
  } catch {
    return null;
  }
}

// The saved statements of `connection`, saved as they are edited.
function useSavedQueries(basePath: string, connection: string): [SavedState | null, SavedQueries | null] {
  const [saved, setSaved] = useState<{ controller: SavedQueries; state: SavedState } | null>(null);
  useEffect(() => {
    const controller = new SavedQueries({
      list: (name) => listSqlQueries(basePath, name),
      create: (query) => createSqlQuery(basePath, query),
      update: (id, change) => updateSqlQuery(basePath, id, change),
      remove: (id) => deleteSqlQuery(basePath, id),
    }, connection, localStore());
    setSaved({ controller, state: controller.getState() });
    const off = controller.subscribe((state) => setSaved({ controller, state }));
    void controller.load();
    // leaving the tab or closing it: what waits is saved now
    const flush = () => {
      if (document.visibilityState === 'hidden') {
        void controller.flush();
      }
    };
    const onHide = () => void controller.flush();
    document.addEventListener('visibilitychange', flush);
    window.addEventListener('pagehide', onHide);
    return () => {
      off();
      document.removeEventListener('visibilitychange', flush);
      window.removeEventListener('pagehide', onHide);
      void controller.dispose();
    };
  }, [basePath, connection]);
  const current = saved?.controller.connection === connection ? saved : null;
  return [current?.state ?? null, current?.controller ?? null];
}

function SaveStatus({ state }: { state: SavedState }) {
  if (!state.available) {
    return <span className="tw:text-xs tw:text-muted-foreground">Draft kept in this browser</span>;
  }
  const text = {
    idle: 'Saved as you type',
    saving: 'Saving…',
    saved: 'Saved',
    error: 'Not saved',
  }[state.status];
  return (
    <span
      className={`tw:flex tw:items-center tw:gap-1 tw:text-xs ${state.status === 'error' ? 'tw:text-destructive' : 'tw:text-muted-foreground'}`}
      data-testid="sql-save-status"
      title={state.error ?? undefined}
    >
      {state.status === 'saved' ? <Check className="tw:size-3" /> : null}
      {text}
    </span>
  );
}

function QueryItem({
  query, active, onOpen, onRename, onDelete,
}: {
  query: SavedSqlQuery;
  active: boolean;
  onOpen: () => void;
  onRename: (name: string) => void;
  onDelete: () => void;
}) {
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(query.name);
  useEffect(() => setName(query.name), [query.name]);
  const done = (keep: boolean) => {
    setEditing(false);
    if (keep) {
      onRename(name);
    } else {
      setName(query.name);
    }
  };
  return (
    <li className={`tw:group tw:flex tw:list-none tw:items-center tw:gap-1 tw:rounded tw:text-sm ${active ? 'tw:bg-accent' : ''}`}>
      {editing ? (
        <input
          // eslint-disable-next-line jsx-a11y/no-autofocus
          autoFocus
          aria-label="Query name"
          className="tw:min-w-0 tw:flex-1 tw:rounded tw:border tw:border-border tw:bg-background tw:px-1 tw:py-0.5 tw:text-sm tw:text-foreground"
          value={name}
          maxLength={200}
          onChange={(e) => setName(e.target.value)}
          onBlur={() => done(true)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              done(true);
            } else if (e.key === 'Escape') {
              done(false);
            }
          }}
        />
      ) : (
        <button
          type="button"
          className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-1 tw:rounded tw:border-0 tw:bg-transparent tw:px-1 tw:py-0.5 tw:text-left tw:text-foreground tw:hover:bg-accent"
          onClick={onOpen}
          onDoubleClick={() => setEditing(true)}
          aria-current={active ? 'true' : undefined}
          title={`Changed ${new Date(query.updatedAt).toLocaleString()}`}
        >
          <FileCode className="tw:size-3.5 tw:shrink-0" />
          <span className="tw:truncate">{query.name}</span>
        </button>
      )}
      {!editing ? (
        <span className="tw:flex tw:shrink-0 tw:opacity-0 tw:group-hover:opacity-100 tw:focus-within:opacity-100">
          <Button size="icon-xs" variant="ghost" onClick={() => setEditing(true)} title="Rename" aria-label={`Rename ${query.name}`}>
            <Pencil />
          </Button>
          <Button size="icon-xs" variant="ghost" onClick={onDelete} title="Delete" aria-label={`Delete ${query.name}`}>
            <Trash2 />
          </Button>
        </span>
      ) : null}
    </li>
  );
}

function TableItem({
  table, type, dialect, onPick,
}: { table: SqlTable; type?: string | null; dialect?: string; onPick: (text: string) => void }) {
  const [open, setOpen] = useState(false);
  const available = !table.unavailable;
  return (
    <li className="tw:group tw:list-none tw:text-sm">
      <div className="tw:flex tw:items-center tw:gap-1">
        <button
          type="button"
          className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-1 tw:rounded tw:border-0 tw:bg-transparent tw:px-1 tw:py-0.5 tw:text-left tw:text-foreground tw:hover:bg-accent"
          onClick={() => setOpen((o) => !o)}
          aria-expanded={open}
          title={table.unavailable ?? (table.cubes.length ? `Cubes: ${table.cubes.join(', ')}` : 'Not in the data model')}
        >
          {open ? <ChevronDown className="tw:size-3 tw:shrink-0" /> : <ChevronRight className="tw:size-3 tw:shrink-0" />}
          {available ? <Table2 className={`tw:size-3.5 tw:shrink-0 ${table.modeled === false ? 'tw:opacity-40' : ''}`} /> : <Lock className="tw:size-3.5 tw:shrink-0 tw:text-muted-foreground" />}
          <span className={`tw:truncate ${available ? '' : 'tw:text-muted-foreground'}`}>{table.table}</span>
          {table.rowFiltered ? (
            <ShieldCheck className="tw:size-3.5 tw:shrink-0 tw:text-primary" aria-label="Rows filtered by your access rules" />
          ) : null}
        </button>
        {available ? (
          <Button
            size="xs"
            variant="ghost"
            className="tw:hidden tw:group-hover:inline-flex tw:focus-visible:inline-flex"
            onClick={() => onPick(starterSql(table, type, dialect))}
            title="Write a SELECT of this table"
          >
            SELECT
          </Button>
        ) : null}
      </div>
      {open ? (
        available ? (
          <ul className="tw:m-0 tw:ml-6 tw:list-none tw:border-l tw:border-border tw:pl-2">
            {table.columns.map((column) => (
              <li key={column}>
                <button
                  type="button"
                  className="tw:w-full tw:cursor-pointer tw:truncate tw:rounded tw:border-0 tw:bg-transparent tw:px-1 tw:text-left tw:font-mono tw:text-xs tw:text-muted-foreground tw:hover:bg-accent tw:hover:text-foreground"
                  onClick={() => onPick(column)}
                  title="Insert into the editor"
                >
                  {column}
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <p className="tw:ml-6 tw:text-xs tw:text-muted-foreground">{table.unavailable}</p>
        )
      ) : null}
    </li>
  );
}

// /explorer/playground/sql: the connection last open, else the first the user may use.
function SqlRunnerIndex({ basePath }: { basePath: string }) {
  const workspace = useWorkspace();
  const [state, setState] = useState<{ to?: string; error?: string } | null>(null);
  useEffect(() => {
    let live = true;
    setState(null);
    fetchSqlConnections(basePath)
      .then(({ connections }) => {
        const names = connections.map((c) => c.name);
        const last = localStore()?.getItem(LAST_CONNECTION_KEY);
        const to = last && names.includes(last) ? last : names[0];
        if (live) {
          setState(to ? { to } : { error: 'No connection is available to you.' });
        }
      })
      .catch((e) => live && setState({ error: e.message }));
    return () => {
      live = false;
    };
  }, [basePath, workspace]);
  if (state?.to) {
    return <Redirect to={sqlRunnerPath(state.to)} />;
  }
  return (
    <div className="tw:p-6 tw:text-sm tw:text-muted-foreground" data-testid="sql-runner">
      {state?.error ? (
        <Alert variant="destructive"><AlertDescription>{state.error}</AlertDescription></Alert>
      ) : 'Loading connections…'}
    </div>
  );
}

export function SqlRunnerPage() {
  const { connection: raw } = useParams<{ connection?: string }>();
  const context = usePlaygroundContext();
  const basePath = context?.basePath || '';
  if (!raw) {
    return <SqlRunnerIndex basePath={basePath} />;
  }
  return <SqlRunner basePath={basePath} connection={decodeURIComponent(raw)} />;
}

function SqlRunner({ basePath, connection }: { basePath: string; connection: string }) {
  const workspace = useWorkspace();
  const history = useHistory();

  const [connections, setConnections] = useState<SqlConnections | null>(null);
  const [tables, setTables] = useState<SqlTables | null>(null);
  const [tablesError, setTablesError] = useState<string | null>(null);
  const [saved, queries] = useSavedQueries(basePath, connection);
  const sql = saved?.sql ?? '';
  const setSql = useCallback((next: string | ((current: string) => string)) => {
    // nothing is written before the user's statements are in
    if (!queries || queries.getState().loading) {
      return;
    }
    queries.edit(typeof next === 'function' ? next(queries.getState().sql) : next);
  }, [queries]);
  const [result, setResult] = useState<SqlResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);
  // A statement that removes or changes data, waiting for the user's word.
  const [pending, setPending] = useState<{ sql: string; statement: string } | null>(null);
  // Read the tables again after a statement that may have changed them.
  const [tablesVersion, setTablesVersion] = useState(0);
  // another statement in the editor: the rows of the last one go
  const switchTo = (open: () => Promise<void> | undefined) => {
    setResult(null);
    setError(null);
    void open();
  };

  useEffect(() => {
    setResult(null);
    setError(null);
    try {
      window.localStorage.setItem(LAST_CONNECTION_KEY, connection);
    } catch {
      // storage blocked
    }
  }, [connection]);

  useEffect(() => {
    let live = true;
    fetchSqlConnections(basePath)
      .then((c) => live && setConnections(c))
      .catch(() => live && setConnections(null));
    return () => {
      live = false;
    };
  }, [basePath, workspace]);

  useEffect(() => {
    let live = true;
    setTables(null);
    setTablesError(null);
    fetchSqlTables(basePath, connection)
      .then((t) => live && setTables(t))
      .catch((e) => live && setTablesError(e.message));
    return () => {
      live = false;
    };
  }, [basePath, connection, workspace, tablesVersion]);

  const execute = useCallback(async (text: string, confirm: boolean) => {
    if (!text.trim() || running) {
      return;
    }
    setRunning(true);
    setError(null);
    try {
      const done = await runSql(basePath, connection, text, undefined, undefined, confirm);
      setResult(done);
      if (done.write && /^(CREATE|DROP|ALTER)\b/.test(done.statement ?? '')) {
        setTablesVersion((v) => v + 1);
      }
    } catch (e: any) {
      const statement = toConfirm(e);
      if (statement) {
        // Nothing ran: the server waits for a confirmation.
        setPending({ sql: text, statement });
      } else {
        setResult(null);
        setError(e.message);
      }
    } finally {
      setRunning(false);
    }
  }, [basePath, connection, running]);
  const run = useCallback(() => execute(sql, false), [execute, sql]);

  const pick = (text: string) => setSql((current) => (text.includes('\n') || !current.trim()
    ? text
    : `${current}${/\s$/.test(current) ? '' : ' '}${text}`));

  // what the editor offers: the tables the user may read, with their columns
  const connectionType = connections?.connections.find((c) => c.name === connection)?.type ?? null;
  // An Azure Storage account lists folders and files, read through functions: none is a table to suggest.
  const readable = useMemo(
    () => (connectionType === 'azurestorage' ? [] : tables?.tables.filter((t) => !t.unavailable) ?? []),
    [tables, connectionType],
  );
  const available = tables?.tables.filter((t) => !t.unavailable).length ?? 0;
  const [panelWidth, startResize, resizeByKey, resetWidth] = useResizable();

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:bg-background tw:text-foreground" data-testid="sql-runner">
      <aside
        className="tw:relative tw:flex tw:shrink-0 tw:flex-col tw:border-r tw:border-border tw:bg-card"
        style={{ width: panelWidth }}
        data-testid="sql-panel"
      >
        {/* drag the edge to resize the panel */}
        <div
          role="separator"
          aria-orientation="vertical"
          aria-label="Resize the panel"
          aria-valuemin={PANEL_WIDTH.min}
          aria-valuemax={PANEL_WIDTH.max}
          aria-valuenow={panelWidth}
          tabIndex={0}
          title="Drag to resize; double-click to reset"
          data-testid="sql-panel-resize"
          className="tw:absolute tw:inset-y-0 tw:-right-1 tw:z-10 tw:w-2 tw:cursor-col-resize tw:hover:bg-primary/30 tw:focus-visible:bg-primary/40 tw:focus-visible:outline-none"
          onPointerDown={startResize}
          onKeyDown={resizeByKey}
          onDoubleClick={resetWidth}
        />
        <div className="tw:flex tw:items-center tw:gap-2 tw:border-b tw:border-border tw:px-3 tw:py-2">
          <Button asChild size="icon-xs" variant="ghost" title="Back to the Playground">
            <Link to={PLAYGROUND}><ArrowLeft /></Link>
          </Button>
          {connections?.connections.length ? (
            <Select value={connection} onValueChange={(name) => history.push(sqlRunnerPath(name))}>
              <SelectTrigger
                size="sm"
                aria-label="Connection"
                data-testid="sql-connection"
                className="tw:min-w-0 tw:flex-1 tw:font-medium"
                title={connections.restricted
                  ? 'The connections of your organization. Your access rules apply to every one.'
                  : 'Every connection'}
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent position="popper">
                {connections.connections.some((c) => c.name === connection) ? null : (
                  <SelectItem value={connection}>
                    <ConnectorIcon type={null} />
                    <span className="tw:truncate">{connection}</span>
                  </SelectItem>
                )}
                {connections.connections.map((c) => (
                  <SelectItem key={c.name} value={c.name}>
                    <ConnectorIcon type={c.type} />
                    <span className="tw:truncate">{c.name}</span>
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : (
            <>
              <ConnectorIcon type={connectionType} />
              <span className="tw:truncate tw:font-medium" title={connection}>{connection}</span>
            </>
          )}
        </div>
        {saved?.available ? (
          <div className="tw:flex tw:max-h-[40%] tw:shrink-0 tw:flex-col tw:border-b tw:border-border" data-testid="sql-queries">
            <div className="tw:flex tw:items-center tw:px-3 tw:pt-2">
              <span className="tw:text-xs tw:font-medium tw:uppercase tw:text-muted-foreground">My queries</span>
              <Button
                size="icon-xs"
                variant="ghost"
                className="tw:ml-auto"
                onClick={() => switchTo(() => queries?.newQuery())}
                title="New query"
                aria-label="New query"
                data-testid="sql-new-query"
              >
                <Plus />
              </Button>
            </div>
            <ul className="tw:m-0 tw:min-h-0 tw:flex-1 tw:space-y-0.5 tw:overflow-auto tw:p-2 tw:pt-1">
              {saved.queries.map((q) => (
                <QueryItem
                  key={q.id}
                  query={q}
                  active={q.id === saved.currentId}
                  onOpen={() => (q.id === saved.currentId ? undefined : switchTo(() => queries?.select(q.id)))}
                  onRename={(name) => void queries?.rename(q.id, name)}
                  onDelete={() => {
                    // eslint-disable-next-line no-alert
                    if (window.confirm(`Delete the query "${q.name}"?`)) {
                      void queries?.remove(q.id);
                    }
                  }}
                />
              ))}
              {saved.currentId === null ? (
                <li className="tw:list-none tw:px-1 tw:py-0.5 tw:text-sm tw:italic tw:text-muted-foreground">
                  New query (saved as you type)
                </li>
              ) : null}
            </ul>
          </div>
        ) : null}
        <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto tw:p-2">
          {tablesError ? (
            <Alert variant="destructive"><AlertDescription>{tablesError}</AlertDescription></Alert>
          ) : null}
          {!tables && !tablesError ? <p className="tw:p-2 tw:text-sm tw:text-muted-foreground">Loading tables…</p> : null}
          {tables ? (
            <>
              <p className="tw:px-1 tw:pb-2 tw:text-xs tw:text-muted-foreground">
                {tables.restricted
                  ? `${available} of ${tables.tables.length} modeled tables available to you. Your access rules filter rows and hide columns as you run.`
                  : `${tables.tables.length} tables. As a platform admin you may read any table of this connection.`}
              </p>
              {tables.schemaError ? (
                <p className="tw:px-1 tw:pb-2 tw:text-xs tw:text-destructive">
                  The database&apos;s own tables could not be listed: {tables.schemaError}
                </p>
              ) : null}
              {tables.tables.length ? (
                <ul className="tw:m-0 tw:list-none tw:space-y-0.5 tw:p-0">
                  {tables.tables.map((t) => <TableItem key={t.table} table={t} type={connectionType} dialect={tables.dialect} onPick={pick} />)}
                </ul>
              ) : (
                <p className="tw:px-1 tw:text-sm tw:text-muted-foreground">No table to list on this connection.</p>
              )}
            </>
          ) : null}
        </div>
      </aside>

      <section className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col">
        <div className="tw:flex tw:flex-col tw:gap-2 tw:border-b tw:border-border tw:p-3">
          {saved?.error ? (
            <Alert variant="destructive"><AlertDescription>{saved.error}</AlertDescription></Alert>
          ) : null}
          {!saved || saved.loading ? (
            <p className="tw:text-sm tw:text-muted-foreground">Loading your queries…</p>
          ) : null}
          <SqlEditor
            value={sql}
            onChange={setSql}
            onRun={run}
            tables={readable}
            dialect={tables?.dialect}
            placeholder={`SELECT … FROM <table> — one SELECT on ${connection}. Ctrl+Space suggests tables, columns and functions.`}
          />
          <div className="tw:flex tw:items-center tw:gap-3">
            <Button onClick={run} disabled={running || !sql.trim()} data-testid="sql-run">
              <Play />
              {running ? 'Running…' : 'Run'}
            </Button>
            {saved && !saved.loading ? <SaveStatus state={saved} /> : null}
            <span className="tw:text-xs tw:text-muted-foreground">
              Ctrl+Enter runs, Ctrl+Space suggests.
              {' '}
              {tables?.canWrite
                ? 'One statement: SELECT reads with your access rules (up to 1,000 rows); INSERT, UPDATE, DELETE, CREATE, DROP, ALTER and the others run as written, and those that remove or change data ask first.'
                : 'Read-only: one SELECT, up to 1,000 rows.'}
            </span>
            {result ? (
              <span className="tw:ml-auto tw:flex tw:items-center tw:gap-2 tw:text-xs tw:text-muted-foreground">
                {result.restricted ? (
                  <Badge variant="secondary" title="Your row filters and blocked columns were applied">
                    <ShieldCheck /> RBAC applied
                  </Badge>
                ) : null}
                {result.rows.length}{result.truncated ? '+' : ''} rows · {result.elapsedMs} ms
              </span>
            ) : null}
          </div>
        </div>

        <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto tw:p-3">
          {error ? (
            <Alert variant="destructive" data-testid="sql-error"><AlertDescription>{error}</AlertDescription></Alert>
          ) : null}
          {result ? (
            result.columns.length ? (
              <Table data-testid="sql-result">
                <TableHeader>
                  <TableRow>
                    <TableHead className="tw:w-12 tw:text-right tw:font-mono tw:text-muted-foreground">#</TableHead>
                    {result.columns.map((c) => <TableHead key={c} className="tw:font-mono">{c}</TableHead>)}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {result.rows.map((row, i) => (
                    // eslint-disable-next-line react/no-array-index-key
                    <TableRow key={i}>
                      <TableCell className="tw:w-12 tw:select-none tw:text-right tw:font-mono tw:text-xs tw:text-muted-foreground" data-testid="sql-row-number">{i + 1}</TableCell>
                      {row.map((cell, j) => (
                        // eslint-disable-next-line react/no-array-index-key
                        <TableCell key={j} className={`tw:font-mono tw:text-xs ${cell == null ? 'tw:text-muted-foreground' : ''}`}>
                          {cellText(cell)}
                        </TableCell>
                      ))}
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            ) : (
              <p className="tw:text-sm tw:text-muted-foreground">
                {result.write ? `${result.statement ?? 'The statement'} ran. ` : ''}
                The statement returned no rows.
              </p>
            )
          ) : null}
          {result?.sql ? (
            <details className="tw:mt-3 tw:text-xs">
              <summary className="tw:cursor-pointer tw:text-muted-foreground">Statement that ran</summary>
              <pre className="tw:mt-1 tw:whitespace-pre-wrap tw:rounded tw:bg-muted tw:p-2 tw:font-mono">{result.sql}</pre>
            </details>
          ) : null}
        </div>
      </section>
      <AlertDialog open={pending !== null} onOpenChange={(open) => !open && setPending(null)}>
        <AlertDialogContent data-testid="sql-confirm">
          <AlertDialogHeader>
            <AlertDialogTitle>Run {pending?.statement}?</AlertDialogTitle>
            <AlertDialogDescription>
              It removes or changes data or structure on {connection}, and cannot be undone here.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <pre className="tw:max-h-48 tw:overflow-auto tw:whitespace-pre-wrap tw:rounded tw:bg-muted tw:p-2 tw:font-mono tw:text-xs">{pending?.sql}</pre>
          <AlertDialogFooter>
            <AlertDialogCancel data-testid="sql-confirm-cancel">Cancel</AlertDialogCancel>
            <AlertDialogAction
              data-testid="sql-confirm-run"
              variant="destructive"
              onClick={() => {
                const next = pending;
                setPending(null);
                if (next) void execute(next.sql, true);
              }}
            >
              Run {pending?.statement}
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </div>
  );
}

export default SqlRunnerPage;
