// The SQL runner of the connections (`/v1/connections/:name/sql`): one statement on a connection.
// A SELECT runs with the user's RBAC applied by the server to the rows and columns of every table
// it reads; any other statement needs `sql_write` and, when it removes or changes data, a confirmation.
// Anyone but a platform admin may run on every connection of their workspace's organization;
// the statements they write are saved for them (`/v1/sql-queries`).

import { authHeaders, onUnauthorized, WORKSPACE_HEADER, workspaceHeaders } from '../../shared/auth';

export const SQL_RUNNER_PATH = '/explorer/playground/sql';

export const sqlRunnerPath = (connection: string) => `${SQL_RUNNER_PATH}/${encodeURIComponent(connection)}`;

export type SqlTable = {
  table: string;
  cubes: string[];
  // The columns the user may read; empty when the table is unavailable.
  columns: string[];
  rowFiltered?: boolean;
  // Why nothing of the table may be read.
  unavailable?: string;
  // false: a table of the database no cube reads (listed to unrestricted users only).
  modeled?: boolean;
};

export type SqlTables = {
  connection: string;
  dialect: string;
  // Whether the user's RBAC applies (false for a platform admin).
  restricted: boolean;
  tables: SqlTable[];
  // Why the database's own tables could not be listed.
  schemaError?: string | null;
  // Whether statements other than a SELECT may run (sql_write on the workspace, or a platform admin).
  canWrite?: boolean;
};

export type SqlResult = {
  connection: string;
  columns: string[];
  rows: unknown[][];
  // The modeled tables the statement read.
  tables: string[];
  restricted: boolean;
  truncated: boolean;
  limit: number;
  elapsedMs: number;
  // The statement that ran, for an unrestricted user only.
  sql: string | null;
  // A statement other than a SELECT ran (INSERT, DROP TABLE, ...): which.
  write?: boolean;
  statement?: string;
};

export type SqlConnection = { name: string; type: string | null };

export type SqlConnections = {
  connections: SqlConnection[];
  // Whether the user's RBAC applies (false for a platform admin).
  restricted: boolean;
};

// A statement saved for its user.
export type SavedSqlQuery = {
  id: string;
  connection: string;
  name: string;
  sql: string;
  createdAt: string;
  updatedAt: string;
};

// `problems`: what the server adds to its refusal (`confirm` for a statement to confirm).
export type ApiError = Error & { status?: number; problems?: any };

// `workspaceId`: the workspace to run in (a dashboard's), instead of the session's.
async function call<T>(url: string, init: RequestInit, workspaceId?: string): Promise<T> {
  const response = await fetch(url, {
    ...init,
    headers: {
      ...authHeaders(),
      ...(workspaceId ? { [WORKSPACE_HEADER]: workspaceId } : workspaceHeaders()),
      ...(init.body ? { 'Content-Type': 'application/json' } : {}),
    },
  });
  onUnauthorized(response);
  let body: any = null;
  try {
    body = await response.json();
  } catch {
    // not JSON
  }
  if (!response.ok) {
    throw Object.assign(new Error(body?.error || `HTTP ${response.status}`), { status: response.status, problems: body?.problems }) as ApiError;
  }
  return body as T;
}

const url = (basePath: string, connection: string, tail: string) => `${basePath.replace(/\/$/, '')}/v1/connections/${encodeURIComponent(connection)}/${tail}`;

export function fetchSqlTables(basePath: string, connection: string, workspaceId?: string): Promise<SqlTables> {
  return call(url(basePath, connection, 'sql-tables'), { method: 'GET' }, workspaceId);
}

// `confirm`: the user confirmed a statement that removes or changes data.
export function runSql(
  basePath: string, connection: string, sql: string, limit?: number, workspaceId?: string, confirm?: boolean,
): Promise<SqlResult> {
  return call(url(basePath, connection, 'sql'), {
    method: 'POST',
    body: JSON.stringify({ sql, limit, ...(confirm ? { confirm: true } : {}) }),
  }, workspaceId);
}

/** The statement (DROP TABLE, DELETE, ...) the server asks to confirm before it runs, or null. */
export function toConfirm(error: unknown): string | null {
  const e = error as ApiError;
  return e?.status === 409 && e.problems?.confirm ? String(e.problems.statement ?? 'This statement') : null;
}

const root = (basePath: string) => basePath.replace(/\/$/, '');

// The connections the user may run a statement on.
export function fetchSqlConnections(basePath: string, workspaceId?: string): Promise<SqlConnections> {
  return call(`${root(basePath)}/v1/sql-connections`, { method: 'GET' }, workspaceId);
}

export async function listSqlQueries(basePath: string, connection: string): Promise<SavedSqlQuery[]> {
  const body = await call<{ queries: SavedSqlQuery[] }>(
    `${root(basePath)}/v1/sql-queries?connection=${encodeURIComponent(connection)}`,
    { method: 'GET' },
  );
  return body.queries;
}

export function createSqlQuery(
  basePath: string,
  query: { connection: string; name: string; sql: string },
): Promise<SavedSqlQuery> {
  return call(`${root(basePath)}/v1/sql-queries`, { method: 'POST', body: JSON.stringify(query) });
}

// Browsers send a `keepalive` request of up to 64 KiB.
const KEEPALIVE_BYTES = 60 * 1024;

// `keepalive` when it fits: a save started as the page closes still reaches the server.
export function updateSqlQuery(
  basePath: string,
  id: string,
  change: { name?: string; sql?: string },
): Promise<SavedSqlQuery> {
  const body = JSON.stringify(change);
  return call(`${root(basePath)}/v1/sql-queries/${encodeURIComponent(id)}`, {
    method: 'PATCH',
    body,
    keepalive: new Blob([body]).size <= KEEPALIVE_BYTES,
  });
}

export async function deleteSqlQuery(basePath: string, id: string): Promise<void> {
  await call(`${root(basePath)}/v1/sql-queries/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

// A ClickHouse string literal, quotes doubled: the SQL runner refuses backslashes.
const chString = (value: string) => `'${value.replace(/'/g, "''")}'`;

// The ClickHouse format a file is read with, by its extension.
function formatOf(name: string): string | null {
  if (/\.parquet$/i.test(name)) return 'Parquet';
  if (/\.csv(\.gz)?$/i.test(name)) return 'CSVWithNames';
  if (/\.tsv(\.gz)?$/i.test(name)) return 'TSVWithNames';
  if (/\.(json|ndjson|jsonl)(\.gz)?$/i.test(name)) return 'JSONEachRow';
  return null;
}

// An entry of an Azure Storage account (`container.folder/` or `container.file`):
// a statement that runs as it is. A folder of data files of one format reads their
// rows (azureBlobStorage); an HDF5 file shows what it holds (h5_ls); anything else
// lists its files at every level (blob_ls, a quick listing on any tree).
function azureStarter(table: SqlTable): string {
  const dot = table.table.indexOf('.');
  const container = chString(table.table.slice(0, dot));
  const entry = table.table.slice(dot + 1);
  const listing = (prefix: string) => [
    'SELECT path, size, last_modified',
    `FROM blob_ls(${container}, ${chString(prefix)})`,
    'ORDER BY path',
    'LIMIT 100',
  ].join('\n');
  if (!entry.endsWith('/')) {
    if (/\.(h5|hdf5|he5)$/i.test(entry)) {
      return `SELECT path, kind, shape, dtype, attributes\nFROM h5_ls(${container}, ${chString(entry)})`;
    }
    const format = formatOf(entry);
    return format
      ? `SELECT *\nFROM azureBlobStorage(${container}, ${chString(entry)}, '${format}')\nLIMIT 100`
      : listing(entry);
  }
  const files = table.columns.filter((c) => !c.endsWith('/'));
  const formats = new Set(files.map(formatOf));
  if (files.length && formats.size === 1 && !formats.has(null)) {
    const extension = /\.[^./]+$/.exec(files[0])?.[0] ?? '';
    return `SELECT *\nFROM azureBlobStorage(${container}, ${chString(`${entry}*${extension}`)}, '${[...formats][0]}')\nLIMIT 100`;
  }
  return listing(entry);
}

// The dialects that quote names with backticks; the others with double quotes.
const BACKTICKS = new Set(['my_sql', 'big_query', 'databricks', 'hive', 'mongo_bi', 'ksql']);

/** A column as SQL: as it is when a plain identifier or already quoted (a model's columns
 * come quoted), else between the dialect's quotes ("Unit ID", `Data Year`). */
export function quoteColumn(name: string, dialect?: string): string {
  if (/^[A-Za-z_][A-Za-z0-9_$]*$/.test(name) || /^(".*"|`.*`|\[.*\])$/.test(name)) return name;
  const q = dialect && BACKTICKS.has(dialect) ? '`' : '"';
  return `${q}${name.split(q).join(q + q)}${q}`;
}

// A starting statement for a table: its columns, a few rows. On an Azure Storage
// connection the "tables" are folders and files, read through functions.
export function starterSql(table: SqlTable, connectionType?: string | null, dialect?: string): string {
  if (connectionType === 'azurestorage') {
    return azureStarter(table);
  }
  const columns = table.columns.length ? table.columns.map((c) => quoteColumn(c, dialect)).join(',\n  ') : '*';
  return `SELECT\n  ${columns}\nFROM ${table.table}\nLIMIT 100`;
}

// A cell as text: null stays visible, objects as JSON.
export function cellText(value: unknown): string {
  if (value === null || value === undefined) {
    return 'null';
  }
  if (typeof value === 'object') {
    return JSON.stringify(value);
  }
  return String(value);
}
