// The SQL runner of one connection, under the Playground in the Data Explorer
// (`/explorer/playground/sql/:connection`): the tables the user may read with
// their columns, a SELECT editor and its rows. The server applies the user's
// RBAC (row filters, blocked columns) to every table the statement reads.

import { useCallback, useEffect, useMemo, useState } from 'react';
import { Link, useParams } from 'react-router-dom';
import {
  ArrowLeft, ChevronDown, ChevronRight, Database, Lock, Play, ShieldCheck, Table2,
} from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  Table, TableBody, TableCell, TableHead, TableHeader, TableRow,
} from '@/components/ui/table';

import { SqlEditor } from './SqlEditor';
import { usePlaygroundContext } from '../../hooks/app-context';
import { useWorkspace } from '../../hooks/workspace';
import {
  cellText, fetchSqlTables, runSql, SqlResult, SqlTable, SqlTables, starterSql,
} from './sqlRunner';

const PLAYGROUND = '/explorer/playground';
const draftKey = (connection: string) => `cubePlayground.sqlRunner.${connection}`;

function readDraft(connection: string): string {
  try {
    return window.localStorage.getItem(draftKey(connection)) ?? '';
  } catch {
    return '';
  }
}

function TableItem({ table, onPick }: { table: SqlTable; onPick: (text: string) => void }) {
  const [open, setOpen] = useState(false);
  const available = !table.unavailable;
  return (
    <li className="tw:list-none tw:text-sm">
      <div className="tw:flex tw:items-center tw:gap-1">
        <button
          type="button"
          className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-1 tw:rounded tw:border-0 tw:bg-transparent tw:px-1 tw:py-0.5 tw:text-left tw:text-foreground tw:hover:bg-accent"
          onClick={() => setOpen((o) => !o)}
          aria-expanded={open}
          title={table.unavailable ?? `Cubes: ${table.cubes.join(', ')}`}
        >
          {open ? <ChevronDown className="tw:size-3 tw:shrink-0" /> : <ChevronRight className="tw:size-3 tw:shrink-0" />}
          {available ? <Table2 className="tw:size-3.5 tw:shrink-0" /> : <Lock className="tw:size-3.5 tw:shrink-0 tw:text-muted-foreground" />}
          <span className={`tw:truncate ${available ? '' : 'tw:text-muted-foreground'}`}>{table.table}</span>
          {table.rowFiltered ? (
            <ShieldCheck className="tw:size-3.5 tw:shrink-0 tw:text-primary" aria-label="Rows filtered by your access rules" />
          ) : null}
        </button>
        {available ? (
          <Button size="xs" variant="ghost" onClick={() => onPick(starterSql(table))} title="Write a SELECT of this table">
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

export function SqlRunnerPage() {
  const { connection: raw } = useParams<{ connection: string }>();
  const connection = decodeURIComponent(raw);
  const context = usePlaygroundContext();
  const basePath = context?.basePath || '';
  const workspace = useWorkspace();

  const [tables, setTables] = useState<SqlTables | null>(null);
  const [tablesError, setTablesError] = useState<string | null>(null);
  const [sql, setSql] = useState(() => readDraft(connection));
  const [result, setResult] = useState<SqlResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [running, setRunning] = useState(false);

  useEffect(() => {
    setSql(readDraft(connection));
    setResult(null);
    setError(null);
  }, [connection]);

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
  }, [basePath, connection, workspace]);

  useEffect(() => {
    try {
      window.localStorage.setItem(draftKey(connection), sql);
    } catch {
      // storage blocked: the draft only lives on this page
    }
  }, [connection, sql]);

  const run = useCallback(async () => {
    if (!sql.trim() || running) {
      return;
    }
    setRunning(true);
    setError(null);
    try {
      setResult(await runSql(basePath, connection, sql));
    } catch (e: any) {
      setResult(null);
      setError(e.message);
    } finally {
      setRunning(false);
    }
  }, [basePath, connection, sql, running]);

  const pick = (text: string) => setSql((current) => (text.includes('\n') || !current.trim()
    ? text
    : `${current}${/\s$/.test(current) ? '' : ' '}${text}`));

  // what the editor offers: the tables the user may read, with their columns
  const readable = useMemo(() => tables?.tables.filter((t) => !t.unavailable) ?? [], [tables]);
  const available = readable.length;

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:bg-background tw:text-foreground" data-testid="sql-runner">
      <aside className="tw:flex tw:w-72 tw:shrink-0 tw:flex-col tw:border-r tw:border-border tw:bg-card">
        <div className="tw:flex tw:items-center tw:gap-2 tw:border-b tw:border-border tw:px-3 tw:py-2">
          <Button asChild size="icon-xs" variant="ghost" title="Back to the Playground">
            <Link to={PLAYGROUND}><ArrowLeft /></Link>
          </Button>
          <Database className="tw:size-4" />
          <span className="tw:truncate tw:font-medium" title={connection}>{connection}</span>
          {tables ? <Badge variant="secondary" className="tw:ml-auto">{tables.dialect}</Badge> : null}
        </div>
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
                  : `${tables.tables.length} modeled tables. As a platform admin you may read any table of this connection.`}
              </p>
              {tables.tables.length ? (
                <ul className="tw:m-0 tw:list-none tw:space-y-0.5 tw:p-0">
                  {tables.tables.map((t) => <TableItem key={t.table} table={t} onPick={pick} />)}
                </ul>
              ) : (
                <p className="tw:px-1 tw:text-sm tw:text-muted-foreground">No cube of the data model reads a table of this connection.</p>
              )}
            </>
          ) : null}
        </div>
      </aside>

      <section className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col">
        <div className="tw:flex tw:flex-col tw:gap-2 tw:border-b tw:border-border tw:p-3">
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
            <span className="tw:text-xs tw:text-muted-foreground">Ctrl+Enter runs, Ctrl+Space suggests. Read-only: one SELECT, up to 1,000 rows.</span>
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
                    {result.columns.map((c) => <TableHead key={c} className="tw:font-mono">{c}</TableHead>)}
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {result.rows.map((row, i) => (
                    // eslint-disable-next-line react/no-array-index-key
                    <TableRow key={i}>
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
              <p className="tw:text-sm tw:text-muted-foreground">The statement returned no rows.</p>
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
    </div>
  );
}

export default SqlRunnerPage;
