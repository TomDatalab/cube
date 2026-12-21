import { AccessGraph } from './access/types';
import { authHeaders, onUnauthorized } from '../../shared/auth';

// The RBAC management API (`/v1/users`, `/v1/organizations`, ...). These
// routes are not scoped to a workspace, so no `X-Cube-Workspace` goes out.

// `id` is the UUID every call names the user by; `username` is what people see.
export type User = {
  id: string;
  username: string;
  name: string | null;
  email: string | null;
  disabled: boolean;
  createdAt: string;
};

export type Organization = {
  id: string;
  name: string;
  slug: string;
  createdAt: string;
  createdBy: string | null;
};

export type Workspace = {
  id: string;
  organizationId: string;
  name: string;
  createdAt: string;
  createdBy: string | null;
};

export const PAGE_SIZE = 50;

// One page of a search, with the total of matches across all pages.
export type Page<T> = { items: T[]; total: number };

export type WorkspaceListing = Workspace & { organizationName: string };

// A connection and the organization that holds it, as the platform admin sees
// every one of them.
export type TrackedConnection = { name: string; organizationId: string; origin: 'created' | 'assigned' };

export const ROLES = ['owner', 'editor', 'viewer'] as const;
export type Role = typeof ROLES[number];

// `user` is the user's id; `username` is null for a subject that no longer
// has a user (show `user` then).
export type Member = { user: string; username: string | null; role: Role };
export type RuleMember = { user: string; username: string | null };
// Someone asked by e-mail to join a workspace, who has not accepted yet.
export type PendingInvitation = { id: string; email: string; role: Role; createdAt: string };

// What to show for a member.
export const memberName = (m: { user: string; username: string | null }) => m.username ?? m.user;

// The workspace permissions an organization's role can grant, in order.
export const PERMISSIONS = [
  'view', 'query', 'read_objects', 'write_objects', 'write_data', 'sql_write', 'read_files', 'write_files',
  'execute', 'manage',
] as const;
export type Permission = typeof PERMISSIONS[number];

export const PERMISSION_LABELS: Record<Permission, string> = {
  view: 'View the workspace',
  query: 'Query data',
  read_objects: 'Read objects',
  write_objects: 'Write objects',
  write_data: 'Write data (forms)',
  sql_write: 'Write with SQL (SQL Runner: INSERT, UPDATE, DELETE, DROP...)',
  read_files: 'Read files (storage)',
  write_files: 'Write files (storage)',
  execute: 'Execute (run pipelines)',
  manage: 'Manage (members, rules, the workspace)',
};

// What a permission implies, as the server adds it: `manage` implies all but
// `sql_write` (granted only on its own; it implies `query`),
// `write_objects` implies `read_objects`, `write_files` implies `read_files`,
// any implies `view`.
export function withImplied(chosen: readonly string[]): Permission[] {
  const has = (p: string) => chosen.includes(p);
  const manage = has('manage');
  return PERMISSIONS.filter((p) => {
    if (p === 'view') return chosen.length > 0;
    if (p === 'read_objects') return manage || has('read_objects') || has('write_objects');
    if (p === 'read_files') return manage || has('read_files') || has('write_files');
    if (p === 'query') return manage || has('query') || has('sql_write');
    if (p === 'sql_write') return has('sql_write');
    return manage || has(p);
  });
}

// A row filter of a role: the member must (not) equal the user's attribute
// `attribute`, or the fixed `values`; exactly one of the two is set.
export type RowFilter = {
  member: string;
  operator: 'equals' | 'notEquals';
  attribute?: string;
  values?: string[];
};

export type Restrictions = { rowFilters: RowFilter[]; blockedMembers: string[] };

// A user's attributes: name -> values.
export type Attributes = Record<string, string[]>;

export type ModelMember = { name: string; title?: string };

export type ModelCube = {
  name: string;
  title?: string;
  measures: ModelMember[];
  dimensions: ModelMember[];
  segments: ModelMember[];
};

// The name of a user attribute: the server's rule, checked here for an inline message.
export const ATTRIBUTE_NAME = /^[a-z0-9_]{1,64}$/;

// Form pairs -> Attributes. Throws on a repeated name. The map has no
// prototype, so names like `constructor` or `__proto__` are plain keys.
export function attributesFromPairs(pairs: { name?: string; values?: string[] }[]): Attributes {
  const attributes: Attributes = Object.create(null);
  for (const { name, values } of pairs) {
    const key = (name || '').trim();
    if (Object.prototype.hasOwnProperty.call(attributes, key)) {
      throw new Error(`The attribute ${key} is listed twice`);
    }
    Object.defineProperty(attributes, key, {
      value: values || [], enumerable: true, writable: true, configurable: true,
    });
  }
  return attributes;
}

// "2 filters · 3 blocked"; "" when the role restricts nothing.
export function restrictionSummary(r: Restrictions): string {
  const parts: string[] = [];
  if (r.rowFilters.length) {
    parts.push(`${r.rowFilters.length} ${r.rowFilters.length === 1 ? 'filter' : 'filters'}`);
  }
  if (r.blockedMembers.length) {
    parts.push(`${r.blockedMembers.length} blocked`);
  }
  return parts.join(' · ');
}

// A role an organization defines, with how many rules use it. Every
// organization has three default roles, `builtin` "owner", "editor" and
// "viewer" (whatever their names now are); the others have `builtin` null.
export type OrgRole = {
  id: string;
  builtin: Role | null;
  organizationId: string;
  name: string;
  permissions: Permission[];
  restrictions: Restrictions;
  rules: number;
  createdAt: string;
  createdBy: string | null;
};

// A named role in one workspace: its members hold a built-in `role`, or the
// organization's role `roleId`, there. `type` is any label (e.g. "finance").
export type Rule = {
  id: string;
  description: string;
  type: string;
  role: Role | null;
  roleId: string | null;
  roleName: string;
  permissions: Permission[];
  workspaceId: string;
  workspaceName: string;
  // A rule on a folder of the workspace grants there only (null: the whole workspace).
  folderId?: string | null;
  folderName?: string | null;
  organizationId: string;
  organizationName: string;
  createdAt: string;
  createdBy: string | null;
};

// A folder of a workspace's objects, as the rules form picks it.
export type FolderChoice = { id: string; name: string; parentId: string | null };

// A group of users of an organization. Placed in rules of that organization,
// its members are members of them. `members` and `rules` are counts.
export type Group = {
  id: string;
  organizationId: string;
  organizationName: string;
  name: string;
  members: number;
  rules: number;
  createdAt: string;
  createdBy: string | null;
};

// What a rule grants: a built-in role or an organization role's id.
export type RuleGrant = { role: Role } | { roleId: string };

export type RulePatch = {
  description?: string;
  type?: string;
  workspaceId?: string;
  // A folder of the rule's workspace; null puts the rule back on the whole workspace.
  folderId?: string | null;
} & Partial<{ role: Role; roleId: string }>;

// A connection of an organization, with the workspaces it is released to.
// `created` by the organization (its owners edit and delete it) or
// `assigned` to it by a platform admin (only platform admins edit, delete or
// unassign it).
export type Connection = {
  name: string;
  type: string | null;
  origin: 'created' | 'assigned';
  workspaces: string[];
};

export type DataSource = { name: string; type: string | null };

// The data sources a platform admin can assign to an organization: never
// `default`, and none that already belongs to an organization.
// The owner of a data source as the Data Source page lists it: its
// organization's name, or `Platform` for one without an organization.
export function ownerLabel(ds: { organization?: { id: string; name: string } | null }): string {
  return ds.organization?.name || 'Platform';
}

// The organizations a connection of `current` can move to, by name.
export function moveTargets(orgs: Organization[], current: string): Organization[] {
  return orgs.filter((o) => o.id !== current).sort((a, b) => a.name.localeCompare(b.name));
}

export function assignableDataSources(sources: DataSource[], owned: Iterable<string>): DataSource[] {
  const taken = new Set(owned);
  return sources.filter((ds) => ds.name !== 'default' && !taken.has(ds.name));
}

export function adminApi(basePath: string) {
  const base = basePath.replace(/\/$/, '');
  const id = encodeURIComponent;

  async function call(method: string, path: string, body?: unknown): Promise<any> {
    const response = await fetch(`${base}${path}`, {
      method,
      headers: {
        ...authHeaders(),
        ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    onUnauthorized(response);
    let json: any = null;
    try {
      json = await response.json();
    } catch {
      // An empty or non-JSON body; the status says enough.
    }
    if (!response.ok) {
      throw new Error(json?.error || `${response.status} ${response.statusText}`);
    }
    return json;
  }

  // `/v1/<resource>?q&...&limit&offset`; an empty `q` is not sent. `page`
  // starts at 1.
  async function search(resource: string, key: string, params: {
    q: string;
    page: number;
    organizationId?: string | null;
    workspaceId?: string | null;
  }): Promise<Page<any>> {
    const query = new URLSearchParams();
    if (params.q) {
      query.set('q', params.q);
    }
    query.set('limit', String(PAGE_SIZE));
    query.set('offset', String((params.page - 1) * PAGE_SIZE));
    if (params.organizationId) {
      query.set('organizationId', params.organizationId);
    }
    if (params.workspaceId) {
      query.set('workspaceId', params.workspaceId);
    }
    const json = await call('GET', `/v1/${resource}?${query}`);
    return { items: json[key], total: json.total };
  }

  const api = {
    searchUsers: (q: string, page: number): Promise<Page<User>> => search('users', 'users', { q, page }),
    searchOrganizations: (q: string, page: number): Promise<Page<Organization>> => search(
      'organizations', 'organizations', { q, page }
    ),
    searchWorkspaces: (opts: {
      q: string;
      organizationId?: string | null;
      page: number;
    }): Promise<Page<WorkspaceListing>> => search('workspaces', 'workspaces', opts),

    searchRules: (opts: {
      q: string;
      organizationId?: string | null;
      workspaceId?: string | null;
      page: number;
    }): Promise<Page<Rule>> => search('rules', 'rules', opts),

    searchGroups: (opts: {
      q: string;
      organizationId?: string | null;
      page: number;
    }): Promise<Page<Group>> => search('groups', 'groups', opts),
    createGroup: (org: string, name: string): Promise<Group> => call(
      'POST', `/v1/organizations/${id(org)}/groups`, { name }
    ),
    renameGroup: (group: string, name: string): Promise<Group> => call(
      'PATCH', `/v1/groups/${id(group)}`, { name }
    ),
    deleteGroup: (group: string) => call('DELETE', `/v1/groups/${id(group)}`),
    groupMembers: async (group: string): Promise<RuleMember[]> => (
      await call('GET', `/v1/groups/${id(group)}/members`)
    ).members.map((m: RuleMember) => ({ user: m.user, username: m.username ?? null })),
    addGroupMember: (group: string, user: string) => call(
      'PUT', `/v1/groups/${id(group)}/members/${id(user)}`
    ),
    removeGroupMember: (group: string, user: string) => call(
      'DELETE', `/v1/groups/${id(group)}/members/${id(user)}`
    ),
    groupRules: async (group: string): Promise<Rule[]> => (
      await call('GET', `/v1/groups/${id(group)}/rules`)
    ).rules,
    addGroupRule: (group: string, rule: string) => call(
      'PUT', `/v1/groups/${id(group)}/rules/${id(rule)}`
    ),
    removeGroupRule: (group: string, rule: string) => call(
      'DELETE', `/v1/groups/${id(group)}/rules/${id(rule)}`
    ),

    users: async (): Promise<User[]> => (await call('GET', '/v1/users')).users,
    createUser: (user: { username: string; name?: string; email?: string; password: string }) => call(
      'POST', '/v1/users', user
    ),
    updateUser: (user: string, patch: { username?: string; name?: string; email?: string; disabled?: boolean }) => call(
      'PATCH', `/v1/users/${id(user)}`, patch
    ),
    // With every access the user has; the server refuses oneself and the
    // only owner of an organization.
    deleteUser: (user: string) => call('DELETE', `/v1/users/${id(user)}`),
    userAttributes: async (user: string): Promise<Attributes> => (
      await call('GET', `/v1/users/${id(user)}/attributes`)
    ).attributes,
    // Replaces the whole set (platform admin only).
    setUserAttributes: async (user: string, attributes: Attributes): Promise<Attributes> => (
      await call('PUT', `/v1/users/${id(user)}/attributes`, { attributes })
    ).attributes,
    access: (user: string): Promise<AccessGraph> => call('GET', `/v1/users/${id(user)}/access`),
    setPassword: (user: string, password: string) => call(
      'PUT', `/v1/users/${id(user)}/password`, { password }
    ),

    organizations: async (): Promise<Organization[]> => (
      await call('GET', '/v1/organizations')
    ).organizations,
    createOrganization: (name: string, owner: string) => call(
      'POST', '/v1/organizations', { name, owner }
    ),
    renameOrganization: (org: string, name: string) => call(
      'PATCH', `/v1/organizations/${id(org)}`, { name }
    ),
    deleteOrganization: (org: string) => call('DELETE', `/v1/organizations/${id(org)}`),
    addOwner: (org: string, user: string) => call(
      'PUT', `/v1/organizations/${id(org)}/owners/${id(user)}`
    ),
    removeOwner: (org: string, user: string) => call(
      'DELETE', `/v1/organizations/${id(org)}/owners/${id(user)}`
    ),

    workspaces: async (org: string): Promise<Workspace[]> => (
      await call('GET', `/v1/organizations/${id(org)}/workspaces`)
    ).workspaces,
    createWorkspace: (org: string, name: string) => call(
      'POST', `/v1/organizations/${id(org)}/workspaces`, { name }
    ),
    renameWorkspace: (ws: string, name: string) => call(
      'PATCH', `/v1/workspaces/${id(ws)}`, { name }
    ),
    deleteWorkspace: (ws: string) => call('DELETE', `/v1/workspaces/${id(ws)}`),
    members: async (ws: string): Promise<Member[]> => (
      await call('GET', `/v1/workspaces/${id(ws)}/members`)
    ).members,
    setMember: (ws: string, user: string, role: Role) => call(
      'PUT', `/v1/workspaces/${id(ws)}/members/${id(user)}`, { role }
    ),
    removeMember: (ws: string, user: string) => call(
      'DELETE', `/v1/workspaces/${id(ws)}/members/${id(user)}`
    ),
    invitations: async (ws: string): Promise<PendingInvitation[]> => (
      await call('GET', `/v1/workspaces/${id(ws)}/invitations`)
    ).invitations,
    invite: (ws: string, email: string, role: Role) => call(
      'POST', `/v1/workspaces/${id(ws)}/invitations`, { email, role }
    ),
    withdrawInvitation: (invitation: string) => call('DELETE', `/v1/invitations/${id(invitation)}`),

    rulesOf: async (ws: string): Promise<Rule[]> => (
      await call('GET', `/v1/workspaces/${id(ws)}/rules`)
    ).rules,
    // With `folderId`, the rule grants in that folder of the workspace only.
    createRule: (ws: string, rule: { description: string; type: string; folderId?: string } & RuleGrant): Promise<Rule> => call(
      'POST', `/v1/workspaces/${id(ws)}/rules`, rule
    ),
    // `workspaceId` moves the rule, with its members, to that workspace.
    updateRule: (rule: string, patch: RulePatch): Promise<Rule> => call(
      'PATCH', `/v1/rules/${id(rule)}`, patch
    ),
    deleteRule: (rule: string) => call('DELETE', `/v1/rules/${id(rule)}`),
    // The workspace's folders the caller reads.
    folders: async (ws: string): Promise<FolderChoice[]> => (
      (await call('GET', `/v1/workspaces/${id(ws)}/folders`)).folders || []
    ).map((f: any) => ({ id: String(f.id), name: String(f.name), parentId: f.parentId ? String(f.parentId) : null })),
    ruleMembers: async (rule: string): Promise<RuleMember[]> => (
      await call('GET', `/v1/rules/${id(rule)}/members`)
    ).members.map((m: RuleMember) => ({ user: m.user, username: m.username ?? null })),
    addRuleMember: (rule: string, user: string) => call(
      'PUT', `/v1/rules/${id(rule)}/members/${id(user)}`
    ),
    removeRuleMember: (rule: string, user: string) => call(
      'DELETE', `/v1/rules/${id(rule)}/members/${id(user)}`
    ),

    roles: async (org: string): Promise<OrgRole[]> => (
      await call('GET', `/v1/organizations/${id(org)}/roles`)
    ).roles,
    createRole: (org: string, role: {
      name: string; permissions: Permission[]; restrictions?: Restrictions;
    }): Promise<OrgRole> => call(
      'POST', `/v1/organizations/${id(org)}/roles`, role
    ),
    // New permissions reach every rule with the role at once.
    updateRole: (role: string, patch: {
      name?: string; permissions?: Permission[]; restrictions?: Restrictions;
    }): Promise<OrgRole> => call(
      'PATCH', `/v1/roles/${id(role)}`, patch
    ),
    // 409 while a rule uses the role.
    deleteRole: (role: string) => call('DELETE', `/v1/roles/${id(role)}`),
    // The cubes (never views) of the organization's connections, for picking
    // restriction members.
    modelMembers: async (org: string): Promise<ModelCube[]> => (
      await call('GET', `/v1/organizations/${id(org)}/model-members`)
    ).cubes,
    workspace: (ws: string): Promise<Workspace> => call('GET', `/v1/workspaces/${id(ws)}`),

    connections: async (org: string): Promise<Connection[]> => (
      await call('GET', `/v1/organizations/${id(org)}/connections`)
    ).connections,
    dataSources: async (): Promise<DataSource[]> => (
      (await call('GET', '/v1/data-sources')).dataSources || []
    ).map((ds) => ({ name: ds.name, type: ds.type ?? null })),
    // The names of the connections released to a workspace.
    releasedConnections: async (ws: string): Promise<string[]> => (
      (await call('GET', `/v1/workspaces/${id(ws)}/connections`)).connections || []
    ).map((c: { name: string }) => c.name),
    // Every connection that belongs to an organization.
    trackedConnections: async (): Promise<TrackedConnection[]> => (
      await call('GET', '/v1/connections')
    ).connections,
    // `dataSources()` without `default` and those an organization holds.
    assignableDataSources: async (): Promise<DataSource[]> => {
      const [sources, tracked] = await Promise.all([api.dataSources(), api.trackedConnections()]);
      return assignableDataSources(sources, tracked.map((c) => c.name));
    },
    assignConnection: (name: string, org: string) => call(
      'PUT', `/v1/connections/${id(name)}/organization`, { organizationId: org }
    ),
    // Takes the connection out of its organization (back to Platform);
    // its releases to that organization's workspaces are withdrawn.
    unassignConnection: (name: string) => call(
      'DELETE', `/v1/connections/${id(name)}/organization`
    ),
    // Moves the connection to another organization; its releases to the
    // old one's workspaces are withdrawn.
    moveConnection: (name: string, org: string) => call(
      'PUT', `/v1/connections/${id(name)}/organization`, { organizationId: org }
    ),
    release: (ws: string, name: string) => call(
      'PUT', `/v1/workspaces/${id(ws)}/connections/${id(name)}`
    ),
    withdraw: (ws: string, name: string) => call(
      'DELETE', `/v1/workspaces/${id(ws)}/connections/${id(name)}`
    ),
  };
  return api;
}

export type AdminApi = ReturnType<typeof adminApi>;
