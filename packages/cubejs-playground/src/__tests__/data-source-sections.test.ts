import { describe, expect, it } from 'vitest';

import {
  dataSourceSections, ownableOrganizations, scopeDataSources, scopeOrganizations,
} from '../pages/DataSources/sections';
import type { MetaGroup } from '../shared/meta-groups';

const digital = { id: 'o1', name: 'Digital' };
const sources = [
  { name: 'default', organization: null },
  { name: 'sofiadb', organization: digital },
  { name: 'example', organization: digital },
  { name: 'stray', organization: { id: 'o9', name: 'Later' } },
];
const groups: MetaGroup[] = [
  {
    slug: '_platform',
    id: null,
    name: 'Platform',
    errors: 0,
    dataSources: [{ name: 'default', cubes: ['users', 'orders'] }],
  },
  {
    slug: 'digital',
    id: 'o1',
    name: 'Digital',
    errors: 3,
    dataSources: [{ name: 'sofiadb', cubes: ['a', 'b', 'c'] }],
  },
];

describe('dataSourceSections', () => {
  it('lists every organization by name, with no Platform section', () => {
    const sections = dataSourceSections(sources, [{ id: 'o2', name: 'ON' }, digital], groups);
    expect(sections.map((s) => s.name)).toEqual(['Digital', 'Later', 'ON']);
    expect(sections.map((s) => s.dataSources.map((d) => d.name))).toEqual([
      ['sofiadb', 'example'], ['stray'], [],
    ]);
  });

  it('counts cubes and errors from the meta groups', () => {
    const sections = dataSourceSections(sources, [digital], groups);
    expect(sections.map((s) => [s.name, s.cubes, s.errors])).toEqual([
      ['Digital', 3, 3], ['Later', 0, 0],
    ]);
  });

  it('leaves errors unknown without groups', () => {
    const sections = dataSourceSections(sources, [], null);
    expect(sections.every((s) => s.errors === null && s.cubes === 0)).toBe(true);
  });
});

describe('scopeDataSources', () => {
  const all = [
    { name: 'sales_pg', organization: { id: 'o1', name: 'Bossa' } },
    { name: 'ops_ch', organization: { id: 'o1', name: 'Bossa' } },
    { name: 'acme_db', organization: { id: 'o2', name: 'Acme' } },
    { name: 'default', organization: null },
  ];

  it('keeps every connection of the chosen workspace\'s organization', () => {
    expect(scopeDataSources(all, { workspace: 'w1', organizationId: null }, 'o1').map((d) => d.name)).toEqual(['sales_pg', 'ops_ch']);
  });

  it('shows none while the workspace\'s organization is not known, or when the workspace is gone', () => {
    expect(scopeDataSources(all, { workspace: 'w1', organizationId: null }, null)).toEqual([]);
  });

  it('keeps the organization\'s data sources for "All workspaces"', () => {
    expect(scopeDataSources(all, { workspace: null, organizationId: 'o1' }, null).map((d) => d.name)).toEqual(['sales_pg', 'ops_ch']);
  });

  it('keeps everything without a scope', () => {
    expect(scopeDataSources(all, { workspace: null, organizationId: null }, null)).toEqual(all);
  });
});

describe('scopeOrganizations', () => {
  const orgs = [{ id: 'o1' }, { id: 'o2' }];

  it('keeps the organization of the chosen workspace, and none until it is known or when it is gone', () => {
    expect(scopeOrganizations(orgs, { workspace: 'w1', organizationId: null }, 'o2')).toEqual([orgs[1]]);
    expect(scopeOrganizations(orgs, { workspace: 'w1', organizationId: null }, null)).toEqual([]);
  });

  it('keeps the chosen organization, or all of them', () => {
    expect(scopeOrganizations(orgs, { workspace: null, organizationId: 'o1' }, null)).toEqual([orgs[0]]);
    expect(scopeOrganizations(orgs, { workspace: null, organizationId: null }, null)).toEqual(orgs);
  });
});

describe('the organizations a data source may be added to', () => {
  const orgs = [digital, { id: 'o2', name: 'Campos' }, { id: 'o3', name: 'Santos' }];

  it('are all of them for a platform admin', () => {
    expect(ownableOrganizations(orgs, { isAdmin: true, owned: [] })).toEqual(orgs);
  });

  it('are only the ones an owner administers, not those it is a member of', () => {
    expect(ownableOrganizations(orgs, { isAdmin: false, owned: [{ id: 'o3' }] }).map((o) => o.name))
      .toEqual(['Santos']);
    expect(ownableOrganizations(orgs, { isAdmin: false, owned: [] })).toEqual([]);
  });
});
