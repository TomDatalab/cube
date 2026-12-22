import type { Scope } from '../../shared/scope';
import type { MetaGroup } from '../../shared/meta-groups';
import { PLATFORM_GROUP } from '../../shared/meta-groups';

type Owned = { name: string; organization?: { id: string; name: string } | null };

export type DataSourceSection<T extends Owned> = {
  // `platform`, or the organization's id.
  key: string;
  name: string;
  dataSources: T[];
  // Cubes and views of the section's model that `/meta` shows.
  cubes: number;
  // The model's problems in the section (`null`: not known).
  errors: number | null;
};

export const PLATFORM_SECTION = 'platform';

// The data sources by owner, as the Data Model page splits the model:
// every organization by name, those without data sources too (the ones
// without an organization, Platform's, are not shown). A data source whose organization is not in `organizations`
// (the list is still loading) gets a section of its own all the same.
export function dataSourceSections<T extends Owned>(
  dataSources: T[],
  organizations: { id: string; name: string }[],
  groups: MetaGroup[] | null
): DataSourceSection<T>[] {
  const byGroup = new Map<string, MetaGroup>();
  (groups || []).forEach((g) => {
    byGroup.set(g.slug === PLATFORM_GROUP ? PLATFORM_SECTION : g.id || g.slug, g);
  });
  const cubesOf = (key: string) => byGroup.get(key)?.dataSources
    .reduce((n, ds) => n + ds.cubes.length, 0) ?? 0;
  const errorsOf = (key: string) => (groups ? byGroup.get(key)?.errors ?? 0 : null);

  const orgs = new Map<string, string>();
  organizations.forEach((o) => orgs.set(o.id, o.name));
  dataSources.forEach((ds) => {
    if (ds.organization && !orgs.has(ds.organization.id)) {
      orgs.set(ds.organization.id, ds.organization.name);
    }
  });

  const section = (key: string, name: string): DataSourceSection<T> => ({
    key,
    name,
    dataSources: dataSources.filter((ds) => (
      key === PLATFORM_SECTION ? !ds.organization : ds.organization?.id === key
    )),
    cubes: cubesOf(key),
    errors: errorsOf(key),
  });

  // Platform (the data sources without an organization: `default`) is not
  // shown: only the organizations are.
  return [
    ...[...orgs.entries()]
      .sort((a, b) => a[1].localeCompare(b[1]))
      .map(([id, name]) => section(id, name)),
  ];
}

// The organizations the top bar's scope shows: the chosen workspace's
// (`workspaceOrg`; none while it is not known, or when the workspace is gone),
// the chosen organization, or all of them.
export function scopeOrganizations<T extends { id: string }>(list: T[], scope: Scope, workspaceOrg: string | null): T[] {
  if (scope.workspace) {
    return workspaceOrg ? list.filter((o) => o.id === workspaceOrg) : [];
  }
  if (scope.organizationId) {
    return list.filter((o) => o.id === scope.organizationId);
  }
  return list;
}

// The data sources the top bar's scope shows: a workspace's are those of
// its organization (`workspaceOrg`; none while it is not known, or when the
// workspace is gone), as the SQL Runner and the forms reach them; an
// organization's ("All workspaces") are its own; without a scope, all.
export function scopeDataSources<T extends { name: string; organization?: { id: string } | null }>(
  list: T[],
  scope: Scope,
  workspaceOrg: string | null,
): T[] {
  if (scope.workspace) {
    return workspaceOrg ? list.filter((d) => d.organization?.id === workspaceOrg) : [];
  }
  if (scope.organizationId) {
    return list.filter((d) => d.organization?.id === scope.organizationId);
  }
  return list;
}

// The organizations a new data source may belong to: any for a platform
// admin; for an organization owner, only those it administers (the server
// refuses the others).
export function ownableOrganizations<T extends { id: string }>(
  list: T[],
  who: { isAdmin: boolean; owned: { id: string }[] },
): T[] {
  if (who.isAdmin) return list;
  const owned = new Set(who.owned.map((o) => o.id));
  return list.filter((o) => owned.has(o.id));
}
