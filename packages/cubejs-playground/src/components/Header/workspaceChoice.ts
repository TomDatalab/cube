type Org = { name: string; slug: string };

const byName = (organizations: Org[]) => [...organizations].sort((a, b) => a.name.localeCompare(b.name));

// The admin's scopes besides workspaces: each organization, by name (the
// Platform scope is not offered).
export function adminOptions(organizations: Org[]): { value: string; label: string }[] {
  return byName(organizations).map((o) => ({ value: o.slug, label: `${o.name} (admin)` }));
}

// The organization an admin's scope moves to: the first by name when the
// scope is Platform (none) or an organization that is gone; `null` keeps it.
export function adminScope(organizations: Org[], organization: string | null): string | null {
  if (organization && organizations.some((o) => o.slug === organization)) {
    return null;
  }
  return byName(organizations)[0]?.slug ?? null;
}

type NextChoiceOptions = {
  current: string | null;
  // Whether the server still lets this user see `current`.
  currentVisible: boolean;
  firstPage: { value: string }[];
  isAdmin: boolean;
};

// What to do once the selector has loaded: `{ choose }` switches workspace
// (null is "Platform (admin)"), `null` keeps the current one.
export function nextChoice({
  current, currentVisible, firstPage, isAdmin,
}: NextChoiceOptions): { choose: string | null } | null {
  if (current && currentVisible) {
    return null;
  }
  // Nothing chosen yet, or a workspace this user no longer sees.
  if (!isAdmin && firstPage.length) {
    return { choose: firstPage[0].value };
  }
  return current ? { choose: null } : null;
}

export type DropdownGroup = {
  organization: string;
  // The organization's scope ("All workspaces"), for admins; null otherwise.
  allValue: string | null;
  items: { value: string; label: string }[];
};

// The rows of the top bar's workspace dropdown: one group per organization,
// by name, its workspaces in the order found. An admin's groups start with
// "All workspaces" and include every organization, even with none found.
export function dropdownGroups(
  workspaces: { value: string; label: string; organization: string }[],
  organizations: Org[],
  isAdmin: boolean,
): DropdownGroup[] {
  const groups = new Map<string, DropdownGroup>();
  if (isAdmin) {
    organizations.forEach((o) => groups.set(o.name, { organization: o.name, allValue: o.slug, items: [] }));
  }
  workspaces.forEach((w) => {
    const group = groups.get(w.organization) ?? { organization: w.organization, allValue: null, items: [] };
    group.items.push({ value: w.value, label: w.label });
    groups.set(w.organization, group);
  });
  return [...groups.values()].sort((a, b) => a.organization.localeCompare(b.organization));
}
