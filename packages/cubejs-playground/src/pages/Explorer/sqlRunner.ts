// The SQL runner of the connections (`/v1/connections/:name/sql`): one SELECT on a connection,
// with the user's RBAC applied by the server to the rows and columns of every table it reads.
// Anyone but a platform admin may run on every connection of their workspace's organization;
// the statements they write are saved for them (`/v1/sql-queries`).

import { authHeaders, onUnauthorized, workspaceHeaders } from '../../shared/auth';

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

export type ApiError = Error & { status?: number };

async function call<T>(url: string, init: RequestInit): Promise<T> {
  const response = await fetch(url, {
    ...init,
    headers: {
      ...authHeaders(),
      ...workspaceHeaders(),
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
    throw Object.assign(new Error(body?.error || `HTTP ${response.status}`), { status: response.status }) as ApiError;
  }
  return body as T;
}

const url = (basePath: string, connection: string, tail: string) => `${basePath.replace(/\/$/, '')}/v1/connections/${encodeURIComponent(connection)}/${tail}`;

export function fetchSqlTables(basePath: string, connection: string): Promise<SqlTables> {
  return call(url(basePath, connection, 'sql-tables'), { method: 'GET' });
}

export function runSql(basePath: string, connection: string, sql: string, limit?: number): Promise<SqlResult> {
  return call(url(basePath, connection, 'sql'), {
    method: 'POST',
    body: JSON.stringify({ sql, limit }),
  });
}

const root = (basePath: string) => basePath.replace(/\/$/, '');

// The connections the user may run a statement on.
export function fetchSqlConnections(basePath: string): Promise<SqlConnections> {
  return call(`${root(basePath)}/v1/sql-connections`, { method: 'GET' });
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
// a statement through azureBlobStorage (its files, or their rows when they are data
// files of one format) or h5_ls (what an HDF5 file holds). A folder of folders gets
// a commented template: reading it would list the whole tree below it.
function azureStarter(table: SqlTable): string {
  const dot = table.table.indexOf('.');
  const container = chString(table.table.slice(0, dot));
  const entry = table.table.slice(dot + 1);
  const listing = (glob: string) => `SELECT _path, _size\nFROM azureBlobStorage(${container}, ${chString(glob)}, 'One')\nLIMIT 100`;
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
  const folders = table.columns.filter((c) => c.endsWith('/'));
  const formats = new Set(files.map(formatOf));
  if (files.length && formats.size === 1 && !formats.has(null)) {
    const extension = /\.[^./]+$/.exec(files[0])?.[0] ?? '';
    return `SELECT *\nFROM azureBlobStorage(${container}, ${chString(`${entry}*${extension}`)}, '${[...formats][0]}')\nLIMIT 100`;
  }
  if (!files.length && folders.length) {
    // Reading a folder of folders lists everything below it: on a large tree that times out.
    // A template instead, to narrow down to the files wanted.
    const shown = folders.slice(0, 3).join(', ') + (folders.length > 3 ? ', …' : '');
    return [
      `-- ${entry} holds only folders (${shown}). Reading it lists every file below it,`,
      '-- too slow on a large tree: name the files, for example:',
      `-- SELECT _path, _size FROM azureBlobStorage(${container}, ${chString(`${entry}${folders[0]}<folder>/*.h5`)}, 'One') LIMIT 100`,
      '-- and open an HDF5 file with:',
      `-- SELECT * FROM h5_ls(${container}, ${chString(`${entry}${folders[0]}<path>.h5`)})`,
      '',
    ].join('\n');
  }
  return listing(`${entry}*`);
}

// A starting statement for a table: its columns, a few rows. On an Azure Storage
// connection the "tables" are folders and files, read through functions.
export function starterSql(table: SqlTable, connectionType?: string | null): string {
  if (connectionType === 'azurestorage') {
    return azureStarter(table);
  }
  const columns = table.columns.length ? table.columns.join(',\n  ') : '*';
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
