// One loader for a dashboard's visuals: a query on the cubes goes to
// `/v1/load`, a query on a source (a connection's table or statement) is
// compiled to SQL and run by the connection's SQL runner, which applies the
// viewer's RBAC, in the dashboard's workspace.

import { createContext, ReactNode, useContext, useMemo } from 'react';

import { authHeaders, onUnauthorized, WORKSPACE_HEADER } from '../../shared/auth';
import { loadRows, Row } from '../Schema/preview';
import { dataHeaders } from './dashboards';
import { compileSourceQuery } from './sourceSql';
import { Source, parseMember } from './sources';

export type Loader = (query: Record<string, any>) => Promise<Row[]>;
type DoFetch = (url: string, init: RequestInit) => Promise<Response>;

const signingOut: DoFetch = (url, init) => fetch(url, init).then((r) => {
  onUnauthorized(r);
  return r;
});

// The answer the server gives while a statement keeps running.
const STILL_RUNNING = /still running/i;
const WAIT_TRIES = 30;

/** Every member a query names: its fields, time fields, order and filters'. */
function membersOf(query: Record<string, any>): string[] {
  const out: string[] = [...(query.measures ?? []), ...(query.dimensions ?? [])];
  (query.timeDimensions ?? []).forEach((t: any) => t?.dimension && out.push(t.dimension));
  const walk = (f: any) => {
    if (!f) return;
    if (Array.isArray(f.and)) f.and.forEach(walk);
    else if (Array.isArray(f.or)) f.or.forEach(walk);
    else if (f.member || f.dimension) out.push(f.member ?? f.dimension);
  };
  (query.filters ?? []).forEach(walk);
  return out;
}

/** A value of the answer as a row holds it: anything but a plain value as its JSON. */
function cell(v: unknown): Row[string] {
  if (v === null || v === undefined) return null;
  if (typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean') return v;
  return JSON.stringify(v);
}

async function answer(response: Response): Promise<any> {
  try {
    return await response.json();
  } catch {
    return null;
  }
}

export function makeLoader({
  basePath, workspaceId, sources, doFetch = signingOut, waitMs = 1000,
}: { basePath: string; workspaceId: string; sources: Source[]; doFetch?: DoFetch; waitMs?: number }): Loader {
  const root = basePath.replace(/\/$/, '');
  const headers = (): Record<string, string> => ({ ...authHeaders(), [WORKSPACE_HEADER]: workspaceId, 'Content-Type': 'application/json' });
  const connectionUrl = (connection: string, tail: string) => `${root}/v1/connections/${encodeURIComponent(connection)}/${tail}`;
  const dialects = new Map<string, Promise<string>>();

  const dialectOf = (connection: string) => {
    let p = dialects.get(connection);
    if (!p) {
      p = doFetch(connectionUrl(connection, 'sql-tables'), { method: 'GET', headers: headers() }).then(async (r) => {
        const body = await answer(r);
        if (!r.ok) throw new Error(body?.error || `HTTP ${r.status}`);
        return String(body?.dialect ?? '');
      });
      // A failure is asked again next time (the connection may come back).
      p.catch(() => dialects.delete(connection));
      dialects.set(connection, p);
    }
    return p;
  };

  const runSource = async (source: Source, query: Record<string, any>): Promise<Row[]> => {
    const dialect = await dialectOf(source.connection);
    const { sql, columns } = compileSourceQuery(source, dialect, query);
    const limit = Number(sql.slice(sql.lastIndexOf('LIMIT ') + 6));
    for (let tries = WAIT_TRIES; ; tries -= 1) {
      const r = await doFetch(connectionUrl(source.connection, 'sql'), {
        method: 'POST', headers: headers(), body: JSON.stringify({ sql, limit }),
      });
      const body = await answer(r);
      if (!r.ok || body?.error) {
        const message = body?.error || `HTTP ${r.status}`;
        if (STILL_RUNNING.test(message) && tries > 1) {
          await new Promise((resolve) => setTimeout(resolve, waitMs));
          continue;
        }
        throw new Error(message);
      }
      const names: string[] = body?.columns ?? [];
      // Snowflake gives unquoted aliases in upper case: match them in any case.
      const at = new Map(names.map((n, i) => [n.toLowerCase(), i]));
      return (body?.rows ?? []).map((row: unknown[]) => {
        const out: Row = {};
        columns.forEach(({ alias, keys }) => {
          const i = at.get(alias.toLowerCase());
          const v = cell(i === undefined ? null : row[i]);
          keys.forEach((k) => { out[k] = v; });
        });
        return out;
      });
    }
  };

  return async (query) => {
    const members = membersOf(query);
    const ids = [...new Set(members.map((m) => parseMember(m)?.sourceId ?? null))];
    if (!ids.some((id) => id !== null)) {
      return loadRows(`${root}/v1/load`, dataHeaders(workspaceId), query as any, doFetch);
    }
    const byId = (id: string) => sources.find((s) => s.id === id);
    const first = ids.find((id): id is string => id !== null)!;
    const source = byId(first);
    if (!source) throw new Error(`This dashboard has no source ${first}`);
    const other = ids.find((id) => id !== first);
    if (other !== undefined) {
      const name = other === null ? 'the cubes' : (byId(other)?.name ?? other);
      throw new Error(`A visual reads one source: remove the fields of ${name}`);
    }
    return runSource(source, query);
  };
}

const LoaderContext = createContext<Loader | null>(null);

/** The dashboard's loader for its visuals, filters and text boxes. */
export function SourcesProvider({
  basePath, workspaceId, sources, children,
}: { basePath: string; workspaceId: string; sources: Source[]; children: ReactNode }) {
  const load = useMemo(() => makeLoader({ basePath, workspaceId, sources }), [basePath, workspaceId, sources]);
  return <LoaderContext.Provider value={load}>{children}</LoaderContext.Provider>;
}

/** The loader in place; outside a dashboard, the cubes' `/v1/load` of the workspace. */
export function useLoader(basePath: string, workspaceId: string): Loader {
  const provided = useContext(LoaderContext);
  return useMemo(() => provided ?? makeLoader({ basePath, workspaceId, sources: [] }), [provided, basePath, workspaceId]);
}
