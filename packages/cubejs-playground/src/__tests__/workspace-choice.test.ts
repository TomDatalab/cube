import { describe, expect, it } from 'vitest';

import {
  adminOptions, adminScope, dropdownGroups, nextChoice,
} from '../components/Header/workspaceChoice';

const w1 = [{ value: 'w1' }];

describe('nextChoice', () => {
  it('keeps a current workspace that is still visible', () => {
    expect(nextChoice({ current: 'w9', currentVisible: true, firstPage: w1, isAdmin: false })).toBeNull();
  });

  it('picks the first workspace when the current one is gone (non-admin)', () => {
    expect(nextChoice({ current: 'w9', currentVisible: false, firstPage: w1, isAdmin: false }))
      .toEqual({ choose: 'w1' });
  });

  it('falls back to Todos when the current one is gone (admin)', () => {
    expect(nextChoice({ current: 'w9', currentVisible: false, firstPage: w1, isAdmin: true }))
      .toEqual({ choose: null });
  });

  it('does nothing without a current workspace and an empty first page (non-admin)', () => {
    expect(nextChoice({ current: null, currentVisible: false, firstPage: [], isAdmin: false })).toBeNull();
  });

  it('picks the first workspace when nothing is chosen yet (non-admin)', () => {
    expect(nextChoice({ current: null, currentVisible: false, firstPage: w1, isAdmin: false }))
      .toEqual({ choose: 'w1' });
  });
});

describe('adminOptions', () => {
  it('lists each organization, without Platform', () => {
    expect(adminOptions([{ name: 'ON', slug: 'on' }, { name: 'Digital', slug: 'digital' }])).toEqual([
      { value: 'digital', label: 'Digital (admin)' },
      { value: 'on', label: 'ON (admin)' },
    ]);
  });
});

describe('adminScope', () => {
  const orgs = [{ name: 'ON', slug: 'on' }, { name: 'Digital', slug: 'digital' }];

  it('opens an admin on the first organization by name instead of Platform', () => {
    expect(adminScope(orgs, null)).toBe('digital');
    expect(adminScope(orgs, '_platform')).toBe('digital');
  });

  it('keeps an organization that still exists', () => {
    expect(adminScope(orgs, 'on')).toBeNull();
  });

  it('leaves an organization that is gone for the first one', () => {
    expect(adminScope(orgs, 'gone')).toBe('digital');
  });

  it('changes nothing without organizations', () => {
    expect(adminScope([], null)).toBeNull();
  });
});

describe('dropdownGroups', () => {
  const workspaces = [
    { value: 'w1', label: 'Sales', organization: 'Bossa' },
    { value: 'w2', label: 'Ops', organization: 'Acme' },
    { value: 'w3', label: 'Marketing', organization: 'Bossa' },
  ];
  const organizations = [{ slug: 'bossa', name: 'Bossa' }, { slug: 'acme', name: 'Acme' }];

  it('lists the workspaces under their organization, organizations by name', () => {
    expect(dropdownGroups(workspaces, organizations, false)).toEqual([
      { organization: 'Acme', allValue: null, items: [{ value: 'w2', label: 'Ops' }] },
      { organization: 'Bossa', allValue: null, items: [{ value: 'w1', label: 'Sales' }, { value: 'w3', label: 'Marketing' }] },
    ]);
  });

  it('starts each organization with "All workspaces" for an admin, even one with no workspace shown', () => {
    const groups = dropdownGroups(workspaces.slice(0, 1), organizations, true);
    expect(groups.map((g) => [g.organization, g.allValue, g.items.length])).toEqual([
      ['Acme', 'acme', 0],
      ['Bossa', 'bossa', 1],
    ]);
  });
});
