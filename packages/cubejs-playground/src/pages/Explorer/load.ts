// A `/load` query in a workspace, signing out on 401.

import { onUnauthorized } from '../../shared/auth';
import { loadRows } from '../Schema/preview';
import { dataHeaders } from './dashboards';

export const doFetch = (url: string, init: RequestInit) => fetch(url, init).then((r) => {
  onUnauthorized(r);
  return r;
});

export const loadQuery = (basePath: string, workspaceId: string, query: Record<string, any>) => loadRows(
  `${basePath.replace(/\/$/, '')}/v1/load`, dataHeaders(workspaceId), query as any, doFetch,
);
