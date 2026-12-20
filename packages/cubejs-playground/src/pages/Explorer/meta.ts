// The cubes and views a dashboard's workspace serves (`/v1/meta`), which the
// server already narrows to what the caller's RBAC rules let them see.

import { useEffect, useState } from 'react';

import { onUnauthorized } from '../../shared/auth';
import { dataHeaders } from './dashboards';

export type Member = { name: string; title: string; type: string };
export type CubeMeta = {
  name: string;
  title: string;
  // 'source': a table or statement of a connection (sources.ts).
  kind: 'cube' | 'view' | 'source';
  // The cubes joined to each other share it (dashboard filters reach across them).
  component?: number;
  measures: Member[];
  dimensions: Member[];
  timeDimensions: Member[];
};

const member = (m: any): Member => ({
  name: String(m.name),
  title: String(m.shortTitle || m.title || m.name),
  type: String(m.type || ''),
});

export function parseMeta(body: any): CubeMeta[] {
  const cubes: any[] = Array.isArray(body?.cubes) ? body.cubes : [];
  return cubes
    .filter((c) => c?.public !== false && c?.isVisible !== false)
    .map((c) => {
      const dims: any[] = (c.dimensions ?? []).filter((d: any) => d?.public !== false && d?.isVisible !== false);
      return {
        name: String(c.name),
        title: String(c.title || c.name),
        kind: c.type === 'view' ? 'view' : 'cube',
        ...(typeof c.connectedComponent === 'number' ? { component: c.connectedComponent } : {}),
        measures: (c.measures ?? []).filter((m: any) => m?.public !== false && m?.isVisible !== false).map(member),
        dimensions: dims.filter((d) => d.type !== 'time').map(member),
        timeDimensions: dims.filter((d) => d.type === 'time').map(member),
      } as CubeMeta;
    })
    .sort((a, b) => a.title.localeCompare(b.title));
}

export async function fetchMeta(basePath: string, workspaceId: string): Promise<CubeMeta[]> {
  const response = await fetch(`${basePath.replace(/\/$/, '')}/v1/meta`, { headers: dataHeaders(workspaceId) });
  onUnauthorized(response);
  const body = await response.json().catch(() => null);
  if (!response.ok) {
    throw new Error(body?.error || `HTTP ${response.status}`);
  }
  return parseMeta(body);
}

export function useWorkspaceMeta(basePath: string, workspaceId: string | null) {
  const [cubes, setCubes] = useState<CubeMeta[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!workspaceId) return undefined;
    let live = true;
    setCubes(null);
    setError(null);
    fetchMeta(basePath, workspaceId).then(
      (c) => live && setCubes(c),
      (e) => live && setError(e?.message || 'Could not read the data model')
    );
    return () => {
      live = false;
    };
  }, [basePath, workspaceId]);

  return { cubes, error };
}

/** A member's title and type, from any cube. */
export function findMember(cubes: CubeMeta[] | null, name: string): Member | undefined {
  for (const c of cubes ?? []) {
    const m = [...c.measures, ...c.dimensions, ...c.timeDimensions].find((x) => x.name === name);
    if (m) return m;
  }
  return undefined;
}
