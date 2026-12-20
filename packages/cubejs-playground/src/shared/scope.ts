// The scope the top bar's selector sets, as the pages filter by it: one
// workspace, or (an admin's "All workspaces") one organization, or nothing.

export type Scope = {
  workspace: string | null;
  // The organization's id; null when there is none, or while its slug is
  // being resolved (then nothing is filtered by organization).
  organizationId: string | null;
};

// The workspaces of `list` the scope shows. A chosen workspace missing from
// the list (gone, or no longer visible) shows none rather than another one.
export function scopeWorkspaces<T extends { id: string; organizationId: string }>(list: T[], scope: Scope): T[] {
  if (scope.workspace) {
    return list.filter((w) => w.id === scope.workspace);
  }
  if (scope.organizationId) {
    return list.filter((w) => w.organizationId === scope.organizationId);
  }
  return list;
}
