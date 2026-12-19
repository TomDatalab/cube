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

// A starting statement for a table: its columns, a few rows.
export function starterSql(table: SqlTable): string {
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
