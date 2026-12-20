import { useEffect, useState } from 'react';

import { adminApi } from '../pages/Admin/api';
import type { Scope } from '../shared/scope';
import { useOrganizationScope, useWorkspace } from './workspace';

const ids = new Map<string, Promise<string | null>>();

// The id of the organization `slug` names (admins only: the organization
// scope is theirs), asked once per page load.
function organizationId(basePath: string, slug: string): Promise<string | null> {
  const key = `${basePath}|${slug}`;
  if (!ids.has(key)) {
    ids.set(key, adminApi(basePath).organizations()
      .then((orgs) => orgs.find((o) => o.slug === slug)?.id ?? null)
      .catch(() => null));
  }
  return ids.get(key)!;
}

// The top bar's scope, for the pages that filter by it.
export function useScope(basePath: string): Scope {
  const workspace = useWorkspace();
  const slug = useOrganizationScope();
  const [orgId, setOrgId] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setOrgId(null);
    if (!workspace && slug) {
      organizationId(basePath, slug).then((id) => {
        if (live) {
          setOrgId(id);
        }
      });
    }
    return () => {
      live = false;
    };
  }, [basePath, workspace, slug]);

  return { workspace, organizationId: workspace ? null : orgId };
}
