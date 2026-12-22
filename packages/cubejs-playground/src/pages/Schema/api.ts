import type { Rbac } from '../../hooks/rbac';
import {
  WORKSPACE_HEADER, authHeaders, getWorkspace, onUnauthorized,
} from '../../shared/auth';
import { playgroundFetch } from '../../shared/helpers';
import type { OrgDetail, OrgSummary } from './tree';
import type { DialectSpec } from './models/dialect';

export const PAGE_SIZE = 50;

export const PLATFORM = '_platform';

export type FileContent = {
  id?: string;
  path?: string;
  content: string;
  version?: number;
  editable?: boolean;
  managedBy?: string | null;
  updatedAt?: string;
  updatedBy?: string | null;
  // Only without RBAC, where the file is on disk.
  absPath?: string;
};

export type OrgNode = Pick<OrgSummary, 'id' | 'slug' | 'name'>;

export class ApiError extends Error {
  status: number;

  // The 400 body's `problems`: `{file, cube, message}`.
  problems?: { file: string; cube: string; message: string }[];

  constructor(message: string, status: number, problems?: ApiError['problems']) {
    super(message);
    this.status = status;
    this.problems = problems;
  }
}

// A node the `/cube/v1` model routes serve: an organization with an id, or
// Platform. Without RBAC the only node has none, and the playground tree
// routes serve it.
const routed = (org: OrgNode) => org.slug === PLATFORM || Boolean(org.id);

async function answer(response: Response): Promise<any> {
  let body: any = null;
  let text = '';
  try {
    text = await response.text();
    body = text ? JSON.parse(text) : null;
  } catch {
    // Not JSON; the text or the status says enough.
  }
  if (!response.ok) {
    throw new ApiError(body?.error || text || `${response.status} ${response.statusText}`, response.status, body?.problems);
  }
  return body;
}

// Who edits a model: `held` when the token asking holds the lock.
export type LockState = { held: boolean; holder: string | null };

// The header a model's writes carry the editor's lock token in.
export const LOCK_HEADER = 'X-Model-Lock';

export type CubeModelView = {
  id: string;
  organizationId: string;
  name: string;
  definition: unknown;
  // The cubes its last build wrote, by name.
  cubeNames: string[];
  version: number;
  updatedAt: string;
  updatedBy: string | null;
  // On a GET: the dialect each connection designs tables in, and what each
  // of those dialects has.
  dialects?: Record<string, string | null>;
  dialectSpecs?: Record<string, DialectSpec>;
};

export function modelApi(rbac: Rbac, basePath = '/cube') {
  const base = basePath.replace(/\/$/, '');
  const enc = encodeURIComponent;
  const owned = rbac.session?.user.ownedOrganizations ?? [];

  // The `/v1` routes: the login token and, unless `extra` names it, no
  // workspace.
  async function call(
    method: string,
    path: string,
    body?: unknown,
    extra: Record<string, string> = {}
  ): Promise<any> {
    const response = await fetch(`${base}/v1${path}`, {
      method,
      headers: {
        ...authHeaders(),
        ...extra,
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    onUnauthorized(response);
    return answer(response);
  }

  const legacy = async (path: string) => answer(await playgroundFetch(`playground/tree${path}`));

  const locked = (lock?: string): Record<string, string> => (lock ? { [LOCK_HEADER]: lock } : {});

  const model = (org: OrgNode) => (
    org.slug === PLATFORM ? '/platform/model' : `/organizations/${enc(org.id!)}/model`
  );

  return {
    async list(q: string, offset: number): Promise<{ organizations: OrgSummary[]; total: number }> {
      if (!rbac.isAdmin) {
        const needle = q.trim().toLowerCase();
        const matching = owned.filter((o) => (
          !needle || o.name.toLowerCase().includes(needle) || o.slug.toLowerCase().includes(needle)
        ));
        return { organizations: matching.slice(offset, offset + PAGE_SIZE), total: matching.length };
      }
      const params = new URLSearchParams({ limit: String(PAGE_SIZE), offset: String(offset) });
      if (q) {
        params.set('q', q);
      }
      const result = await legacy(`?${params}`);
      // Platform is hidden in the interface: only organizations are listed.
      const all: OrgSummary[] = result.organizations || [];
      const organizations = all.filter((o) => o.slug !== PLATFORM);
      return { organizations, total: Math.max(0, (result.total || 0) - (all.length - organizations.length)) };
    },

    detail(org: OrgNode): Promise<OrgDetail> {
      return routed(org) ? call('GET', model(org)) : legacy(`/${enc(org.slug)}`);
    },

    // `id` is the file's id; without RBAC, its path.
    file(org: OrgNode, id: string): Promise<FileContent> {
      if (!routed(org)) {
        return legacy(`/${enc(org.slug)}/files/${id.split('/').map(enc).join('/')}`);
      }
      return call('GET', `${model(org)}/files/${enc(id)}`);
    },

    save(org: OrgNode, id: string, content: string, version: number): Promise<OrgDetail> {
      return call('PUT', `${model(org)}/files/${enc(id)}`, { content, version });
    },

    async remove(org: OrgNode, id: string, version: number): Promise<void> {
      await call('DELETE', `${model(org)}/files/${enc(id)}?version=${version}`);
    },

    // `tables`: `[<dataSource>.<schema>, table]` pairs.
    // Without RBAC the files go to disk through `playground/generate-schema`,
    // which also wants the format and the tables' columns.
    async generate(
      org: OrgNode,
      tables: [string, string][],
      legacyOptions?: { format: string; tablesSchema: Record<string, unknown> }
    ): Promise<void> {
      if (routed(org)) {
        await call('POST', `${model(org)}/generate`, { tables });
        return;
      }
      await answer(await playgroundFetch('playground/generate-schema', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ ...legacyOptions, tables }),
      }));
    },

    // Platform admins only; `null` moves the file to Platform.
    async move(id: string, organizationId: string | null): Promise<void> {
      await call('PUT', `/model/files/${enc(id)}/organization`, { organizationId });
    },

    // Models (RBAC only): a canvas of joined tables built into one cube.
    async models(org: OrgNode): Promise<CubeModelView[]> {
      return (await call('GET', `/organizations/${enc(org.id!)}/cube-models`)).models || [];
    },

    model(id: string): Promise<CubeModelView> {
      return call('GET', `/cube-models/${enc(id)}`);
    },

    createModel(org: OrgNode, name: string, definition: unknown): Promise<CubeModelView> {
      return call('POST', `/organizations/${enc(org.id!)}/cube-models`, { name, definition });
    },

    saveModel(
      id: string,
      change: { name?: string; definition?: unknown; version: number },
      lock?: string
    ): Promise<CubeModelView> {
      return call('PUT', `/cube-models/${enc(id)}`, change, locked(lock));
    },

    async deleteModel(id: string, version: number, lock?: string): Promise<void> {
      await call('DELETE', `/cube-models/${enc(id)}?version=${version}`, undefined, locked(lock));
    },

    // Claims the edit lock when it is free, expired or already ours;
    // renewing it is claiming it again.
    lockModel(id: string, token: string): Promise<LockState> {
      return call('POST', `/cube-models/${enc(id)}/lock`, { token });
    },

    // Takes the lock from whoever holds it.
    takeModelLock(id: string, token: string): Promise<LockState> {
      return call('POST', `/cube-models/${enc(id)}/lock/take`, { token });
    },

    // `keepalive`: the release still goes out from `pagehide`.
    async releaseModelLock(id: string, token: string): Promise<void> {
      const response = await fetch(`${base}/v1/cube-models/${enc(id)}/lock?token=${enc(token)}`, {
        method: 'DELETE',
        headers: authHeaders(),
        keepalive: true,
      });
      onUnauthorized(response);
      await answer(response);
    },

    // The script of `definition` in its connection's dialect; runs nothing.
    modelSql(
      id: string,
      definition: unknown,
      options: { drop?: boolean; onlyNew?: boolean; only?: string[] }
    ): Promise<{ script: string }> {
      return call('POST', `/cube-models/${enc(id)}/sql`, { definition, options });
    },

    buildModel(
      id: string,
      force?: boolean,
      lock?: string
    ): Promise<{
      cubes: { cubeName: string; fileName: string; content: string }[];
      // Files of cubes no longer in the model, deleted by the build.
      removed: string[];
      detail: OrgDetail;
    }> {
      return call('POST', `/cube-models/${enc(id)}/build`, { force }, locked(lock));
    },

    createTables(
      id: string,
      version: number,
      dryRun: boolean,
      lock?: string
    ): Promise<{
      statements?: string[];
      // What the database leaves out of the tables, said once.
      notes?: string[];
      // Each connection's statements and notes, by connection name;
      // `statements` and `notes` are the model's own connection's.
      groups?: { dataSource: string; statements: string[]; notes?: string[] }[];
      model?: CubeModelView;
      created?: string[];
      error?: string;
      detail?: OrgDetail;
    }> {
      // Running the statements asks `execute` on the chosen workspace, as
      // `/v1/execute` does.
      const workspace = getWorkspace();
      return call(
        'POST',
        `/cube-models/${enc(id)}/create-tables`,
        { version, dryRun },
        { ...(workspace ? { [WORKSPACE_HEADER]: workspace } : {}), ...locked(lock) }
      );
    },

    async workspaces(org: OrgNode): Promise<{ id: string; name: string }[]> {
      return (await call('GET', `/organizations/${enc(org.id!)}/workspaces`)).workspaces || [];
    },

    // The names of the connections released to a workspace.
    async released(workspaceId: string): Promise<string[]> {
      const { connections = [] } = await call('GET', `/workspaces/${enc(workspaceId)}/connections`);
      return connections.map((c: { name: string }) => c.name);
    },
  };
}

export type OpenBlock = { disabled: boolean; hint?: string; warning?: string };

// Whether "Open in Playground" works for a cube, and what to tell the user.
// `released` is null until the connections of the chosen workspace are known.
export function openBlock(
  cube: { dataSource: string; measures?: unknown[]; dimensions?: unknown[] },
  ctx: {
    owner: boolean;
    workspaces: { id: string; name: string }[];
    chosen: string | null;
    released: string[] | null;
  }
): OpenBlock {
  if (!(cube.measures?.length || cube.dimensions?.length)) {
    return { disabled: true, hint: 'The cube has no members' };
  }
  if (ctx.owner && !ctx.workspaces.length) {
    return { disabled: true, hint: 'Create a workspace in this organization to query it' };
  }
  const workspace = ctx.workspaces.find((w) => w.id === ctx.chosen);
  if (workspace && ctx.released && !ctx.released.includes(cube.dataSource)) {
    return {
      disabled: false,
      warning: `Release the connection ${cube.dataSource} to the workspace ${workspace.name}`,
    };
  }
  return { disabled: false };
}
