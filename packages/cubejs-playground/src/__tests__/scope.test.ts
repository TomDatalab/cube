import { describe, expect, it } from 'vitest';

import { scopeWorkspaces } from '../shared/scope';

const ws = [
  { id: 'w1', organizationId: 'o1' },
  { id: 'w2', organizationId: 'o1' },
  { id: 'w3', organizationId: 'o2' },
];

describe('the workspace scope of the top bar', () => {
  it('keeps only the chosen workspace', () => {
    expect(scopeWorkspaces(ws, { workspace: 'w2', organizationId: null })).toEqual([ws[1]]);
  });

  it('shows nothing for a workspace this user no longer sees, never another one', () => {
    expect(scopeWorkspaces(ws, { workspace: 'gone', organizationId: null })).toEqual([]);
  });

  it('keeps every workspace of the chosen organization ("All workspaces")', () => {
    expect(scopeWorkspaces(ws, { workspace: null, organizationId: 'o1' })).toEqual([ws[0], ws[1]]);
  });

  it('keeps everything without a scope, or while the organization is not known yet', () => {
    expect(scopeWorkspaces(ws, { workspace: null, organizationId: null })).toEqual(ws);
  });
});
