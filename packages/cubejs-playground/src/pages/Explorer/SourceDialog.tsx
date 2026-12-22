// A dashboard source: a table, or a SQL statement, of a connection the user
// may run on. Lists come from the SQL runner, in the dashboard's workspace,
// so they show what the user's RBAC lets them read; the columns' kinds are
// guessed from a sample of rows and can be changed in the Data pane.

import { useEffect, useState } from 'react';
import { Database, Table2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';
import { EmptyState, FormDialog, SearchInput, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { connectorLook } from '../../shared/connector-logo';
import { cellText, fetchSqlConnections, fetchSqlTables, runSql, SqlConnection, SqlTables } from './sqlRunner';
import { quoteIdent, unquote } from './sourceSql';
import { guessKinds, newSourceId, Source } from './sources';

// Rows read to guess the columns' kinds; rows shown in the preview.
export const SAMPLE_ROWS = 200;
const PREVIEW_ROWS = 20;

type Mode = 'table' | 'sql';

function ConnectorIcon({ type }: { type?: string | null }) {
  const look = connectorLook(type);
  const title = look?.title ?? type ?? 'Database';
  return look?.logo
    ? <img src={look.logo} alt={title} title={title} className="tw:size-4 tw:shrink-0 tw:object-contain" />
    : <Database className="tw:size-4 tw:shrink-0" aria-label={title} />;
}

/** A table's name for people: its parts without quotes (`dfos`.`x` → dfos.x). */
const tableTitle = (table: string) => (table.match(/"(?:[^"]|"")*"|`(?:[^`]|``)*`|\[[^\]]*\]|[^.]+/g) ?? [table]).map(unquote).join('.');

const choice = (on: boolean) => cn('tw:w-full tw:justify-start tw:gap-2 tw:font-normal', on && 'tw:bg-accent tw:font-medium');

export function SourceDialog({
  basePath, workspaceId, initial, existing = [], onSave, onClose,
}: {
  basePath: string;
  workspaceId: string;
  initial?: Source;
  existing?: Source[];
  onSave: (source: Source) => void;
  onClose: () => void;
}) {
  const [connections, setConnections] = useState<SqlConnection[] | null>(null);
  const [connection, setConnection] = useState<string | null>(initial?.connection ?? null);
  const [tables, setTables] = useState<SqlTables | null>(null);
  const [mode, setMode] = useState<Mode>(initial?.sql !== undefined ? 'sql' : 'table');
  const [table, setTable] = useState<string | null>(initial?.table ?? null);
  const [sql, setSql] = useState(initial?.sql ?? '');
  const [name, setName] = useState(initial?.name ?? '');
  const [search, setSearch] = useState('');
  const [preview, setPreview] = useState<{ columns: string[]; rows: unknown[][] } | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    fetchSqlConnections(basePath, workspaceId).then(
      (c) => live && setConnections(c.connections),
      (e) => live && setError(e?.message || 'Could not list the connections'),
    );
    return () => { live = false; };
  }, [basePath, workspaceId]);

  useEffect(() => {
    if (!connection) return undefined;
    let live = true;
    setTables(null);
    fetchSqlTables(basePath, connection, workspaceId).then(
      (t) => live && setTables(t),
      (e) => live && setError(e?.message || 'Could not list the tables'),
    );
    return () => { live = false; };
  }, [basePath, workspaceId, connection]);

  const sqlName = () => `SQL ${existing.filter((s) => s.sql !== undefined).length + 1}`;
  const statement = () => {
    if (mode === 'sql') return sql.trim().replace(/;\s*$/, '');
    const t = tables?.tables.find((x) => x.table === table);
    if (!t || !tables) return '';
    return `SELECT ${t.columns.map((c) => quoteIdent(unquote(c), tables.dialect)).join(', ')} FROM ${t.table}`;
  };

  const run = async (limit: number) => runSql(basePath, connection as string, statement(), limit, workspaceId);

  const showPreview = async () => {
    setBusy(true);
    setError(null);
    try {
      const r = await run(PREVIEW_ROWS);
      setPreview({ columns: r.columns, rows: r.rows });
    } catch (e: any) {
      setError(e?.message || 'The statement failed');
    } finally {
      setBusy(false);
    }
  };

  const save = async () => {
    setBusy(true);
    setError(null);
    // A restricted user's statement is checked as written in the runner, where a
    // WITH is allowed only at the start: inside a visual's subquery it is refused.
    if (mode === 'sql' && tables?.restricted && /^\s*with\b/i.test(sql)) {
      setError('Write the statement without WITH: a dashboard reads it as a subquery, where your access rules allow none. Use a subquery in FROM instead.');
      setBusy(false);
      return;
    }
    try {
      const r = await run(SAMPLE_ROWS);
      let columns = r.columns;
      let rows = r.rows;
      if (mode === 'table') {
        // The columns the user may read, in the table's order.
        const known = (tables?.tables.find((x) => x.table === table)?.columns ?? []).map(unquote);
        // In any case: a database may answer names in upper case (Snowflake).
        const at = new Map(r.columns.map((c, i) => [c.toLowerCase(), i]));
        columns = known;
        rows = r.rows.map((row) => known.map((c) => {
          const i = at.get(c.toLowerCase());
          return i === undefined ? null : row[i];
        }));
      } else if (!columns.length) {
        setError('The statement returned no rows: its fields come from its rows');
        return;
      }
      const kinds = guessKinds(columns, rows);
      const before = new Map((initial?.columns ?? []).map((c) => [c.name, c.kind]));
      onSave({
        id: initial?.id ?? newSourceId(existing),
        name: name.trim() || (mode === 'table' ? tableTitle(table as string) : sqlName()),
        connection: connection as string,
        ...(mode === 'table' ? { table: table as string } : { sql: statement() }),
        // A kind the user set before stays.
        columns: columns.map((c, i) => ({ name: c, kind: before.get(c) ?? kinds[i] })),
      });
    } catch (e: any) {
      setError(e?.message || 'The statement failed');
    } finally {
      setBusy(false);
    }
  };

  const ready = !!connection && (mode === 'table' ? !!table : sql.trim() !== '');
  const term = search.trim().toLowerCase();
  const shownTables = (tables?.tables ?? []).filter((t) => !term || t.table.toLowerCase().includes(term));

  return (
    <FormDialog
      open
      title={initial ? 'Edit data source' : 'Add a data source'}
      description="A table or a SQL statement of a connection. What you may read of it follows your access rules."
      onClose={onClose}
      onOk={save}
      okText={initial ? 'Save' : 'Add'}
      saving={busy}
      okDisabled={!ready}
      className="tw:sm:max-w-3xl"
      footer={(
        <>
          {mode === 'sql' ? (
            <Button variant="ghost" className="tw:mr-auto" data-testid="source-preview" disabled={!ready || busy} onClick={showPreview}>
              Run preview
            </Button>
          ) : null}
          <Button variant="outline" onClick={onClose}>Cancel</Button>
          <Button data-testid="source-save" disabled={!ready || busy} onClick={save}>
            {busy ? <Spinner className="tw:text-current" /> : null}
            {initial ? 'Save' : 'Add'}
          </Button>
        </>
      )}
    >
      <div className="tw:grid tw:min-h-72 tw:grid-cols-[13rem_1fr] tw:gap-3">
        <div className="tw:flex tw:flex-col tw:gap-1 tw:overflow-y-auto tw:border-r tw:border-border tw:pr-2">
          <div className="tw:px-1 tw:text-[11px] tw:font-semibold tw:uppercase tw:tracking-wide tw:text-primary">Connections</div>
          {connections === null ? <Spinner /> : null}
          {connections?.length === 0 ? <EmptyState>No connection you may run on.</EmptyState> : null}
          {(connections ?? []).map((c) => (
            <Button
              key={c.name}
              variant="ghost"
              size="sm"
              className={choice(c.name === connection)}
              data-testid={`source-connection-${c.name}`}
              onClick={() => {
                setConnection(c.name);
                setTable(null);
                setPreview(null);
                setError(null);
              }}
            >
              <ConnectorIcon type={c.type} />
              <span className="tw:truncate">{c.name}</span>
            </Button>
          ))}
        </div>
        <div className="tw:flex tw:min-w-0 tw:flex-col tw:gap-2">
          <div className="tw:flex tw:gap-1" role="tablist">
            {(['table', 'sql'] as Mode[]).map((m) => (
              <Button
                key={m}
                variant={mode === m ? 'secondary' : 'ghost'}
                size="sm"
                role="tab"
                aria-selected={mode === m}
                data-testid={`source-mode-${m}`}
                onClick={() => { setMode(m); setPreview(null); setError(null); }}
              >
                {m === 'table' ? 'Table' : 'SQL'}
              </Button>
            ))}
          </div>
          {!connection ? <EmptyState>Choose a connection.</EmptyState> : null}
          {connection && mode === 'table' ? (
            <>
              <SearchInput value={search} onChange={setSearch} placeholder="Search tables" />
              <div className="tw:max-h-64 tw:overflow-y-auto">
                {tables === null ? <Spinner /> : null}
                {tables && !tables.tables.length ? <EmptyState>No table you may read.</EmptyState> : null}
                {shownTables.map((t) => (
                  <Button
                    key={t.table}
                    variant="ghost"
                    size="sm"
                    className={choice(t.table === table)}
                    disabled={!!t.unavailable || !t.columns.length}
                    title={t.unavailable ?? t.columns.join(', ')}
                    data-testid={`source-table-${t.table}`}
                    onClick={() => {
                      setTable(t.table);
                      if (!name.trim() || (table && name === tableTitle(table))) setName(tableTitle(t.table));
                    }}
                  >
                    <Table2 className="tw:size-4 tw:shrink-0" />
                    <span className="tw:truncate" title={t.table}>{tableTitle(t.table)}</span>
                    <span className="tw:ml-auto tw:text-xs tw:text-muted-foreground">{t.columns.length}</span>
                  </Button>
                ))}
              </div>
            </>
          ) : null}
          {connection && mode === 'sql' ? (
            <Textarea
              value={sql}
              onChange={(e) => setSql(e.target.value)}
              rows={7}
              spellCheck={false}
              className="tw:font-mono tw:text-xs"
              placeholder="SELECT …"
              data-testid="source-sql"
            />
          ) : null}
          {connection ? (
            <label className="tw:flex tw:items-center tw:gap-2 tw:text-sm">
              <span className="tw:shrink-0">Name</span>
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder={mode === 'sql' ? sqlName() : 'The table'} data-testid="source-name" />
            </label>
          ) : null}
          {error ? <p className="tw:text-xs tw:text-destructive" data-testid="source-error">{error}</p> : null}
          {preview ? (
            <div className="tw:max-h-48 tw:overflow-auto tw:rounded tw:border tw:border-border" data-testid="source-preview-rows">
              <table className="tw:w-full tw:text-xs">
                <thead>
                  <tr>{preview.columns.map((c) => <th key={c} className="tw:px-2 tw:py-1 tw:text-left">{c}</th>)}</tr>
                </thead>
                <tbody>
                  {preview.rows.map((row, i) => (
                    // eslint-disable-next-line react/no-array-index-key
                    <tr key={i} className="tw:border-t tw:border-border">
                      {row.map((v, j) => <td key={preview.columns[j] ?? j} className="tw:px-2 tw:py-1">{cellText(v)}</td>)}
                    </tr>
                  ))}
                </tbody>
              </table>
              {!preview.rows.length ? <EmptyState>No rows.</EmptyState> : null}
            </div>
          ) : null}
        </div>
      </div>
    </FormDialog>
  );
}
