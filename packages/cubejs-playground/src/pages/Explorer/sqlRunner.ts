// The SQL runner of the connections (`/v1/connections/:name/sql`): one SELECT on a connection,
// with the user's RBAC applied by the server to the rows and columns of every table it reads.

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
};

export type SqlTables = {
  connection: string;
  dialect: string;
  // Whether the user's RBAC applies (false for a platform admin).
  restricted: boolean;
  tables: SqlTable[];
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
    throw Object.assign(new Error(body?.error || `HTTP ${response.status}`), { status: response.status });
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
