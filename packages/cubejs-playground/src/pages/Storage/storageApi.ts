// Storage: the files of a workspace's storage folders (`kind = "storage"`),
// kept in the server's object store. Every call goes through the RBAC API with
// the session's token; the server decides (`read_files` / `write_files` /
// `manage` on the folder) and says so with `canWrite` / `canManage`.

import { authHeaders, onUnauthorized } from '../../shared/auth';
import {
  base, createFolder, failure, Folder, listFolders, send,
} from '../Explorer/dashboards';

export const STORAGE_KIND = 'storage';
export const STORAGE_PATH = '/storage/files';

export type StorageFile = { name: string; size: number; modified: string | null };

/** The error of a call, with the server's status (503: storage is off). */
export type StorageError = Error & { status?: number };

export const isStorageOff = (e: unknown) => (e as StorageError)?.status === 503;

const folderUrl = (basePath: string, folderId: string) => `${base(basePath)}/v1/folders/${encodeURIComponent(folderId)}`;
const fileUrl = (basePath: string, folderId: string, name: string) => `${folderUrl(basePath, folderId)}/files/${encodeURIComponent(name)}`;

/** A root storage folder (`public` or `private`): it cannot be renamed, moved or deleted. */
export const isRootFolder = (f: Pick<Folder, 'parentId'>) => f.parentId == null;

/** What a root folder gives, under its name. */
export function rootHint(f: Pick<Folder, 'parentId' | 'name'>): string | undefined {
  if (!isRootFolder(f)) return undefined;
  if (f.name === 'public') return 'whole organization reads';
  if (f.name === 'private') return 'workspace only';
  return undefined;
}

export function listStorageFolders(basePath: string, workspaceId: string): Promise<Folder[]> {
  return listFolders(basePath, workspaceId, STORAGE_KIND);
}

/** A subfolder (storage folders always have a parent: the root ones come with the workspace). */
export function createStorageFolder(basePath: string, workspaceId: string, name: string, parentId: string): Promise<Folder> {
  return createFolder(basePath, workspaceId, { name, parentId, kind: STORAGE_KIND });
}

export async function listFiles(basePath: string, folderId: string): Promise<StorageFile[]> {
  const r = await send(`${folderUrl(basePath, folderId)}/files`, 'GET');
  if (r.status !== 200) throw failure(r);
  const files: StorageFile[] = (r.body?.files ?? []).map((f: any) => ({
    name: String(f.name ?? ''),
    size: Number(f.size ?? 0),
    modified: f.modified ? String(f.modified) : null,
  }));
  return files.sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
}

// The Files overview (`GET /v1/storage/overview[?q=]`): per workspace, what the storage folders the
// caller reads hold, and a search over their files' names.

export type StorageWorkspaceStats = {
  id: string;
  folders: number;
  files: number;
  bytes: number;
  modified: string | null;
  // The folder a click opens: its public one, when readable.
  rootId: string | null;
};

export type StorageMatch = {
  workspaceId: string;
  folderId: string;
  // `public/Reports`.
  path: string;
  name: string;
  size: number;
  modified: string | null;
};

export type StorageOverview = { workspaces: StorageWorkspaceStats[]; matches: StorageMatch[] };

export async function fetchStorageOverview(basePath: string, q?: string): Promise<StorageOverview> {
  const query = q && q.trim() ? `?q=${encodeURIComponent(q.trim())}` : '';
  const r = await send(`${base(basePath)}/v1/storage/overview${query}`, 'GET');
  if (r.status !== 200) throw failure(r);
  const str = (v: any) => (v == null ? null : String(v));
  return {
    workspaces: (r.body?.workspaces ?? []).map((w: any) => ({
      id: String(w.id),
      folders: Number(w.folders ?? 0),
      files: Number(w.files ?? 0),
      bytes: Number(w.bytes ?? 0),
      modified: str(w.modified),
      rootId: str(w.rootId),
    })),
    matches: (r.body?.matches ?? []).map((m: any) => ({
      workspaceId: String(m.workspaceId),
      folderId: String(m.folderId),
      path: String(m.path ?? ''),
      name: String(m.name ?? ''),
      size: Number(m.size ?? 0),
      modified: str(m.modified),
    })),
  };
}

async function errorOf(response: Response): Promise<StorageError> {
  let body: any = null;
  try {
    body = await response.json();
  } catch {
    // Not JSON.
  }
  return failure({ status: response.status, body });
}

/** Uploads `file` into the folder, replacing a file of the same name. True when it replaced one (200). */
export async function uploadFile(basePath: string, folderId: string, file: File): Promise<boolean> {
  const response = await fetch(fileUrl(basePath, folderId, file.name), {
    method: 'PUT',
    headers: { ...authHeaders(), 'Content-Type': file.type || 'application/octet-stream' },
    body: file,
  });
  onUnauthorized(response);
  if (response.status !== 201 && response.status !== 200) throw await errorOf(response);
  return response.status === 200;
}

/** The file's bytes, with the session (a plain link would not send the token). */
export async function fetchFile(basePath: string, folderId: string, name: string): Promise<Blob> {
  const response = await fetch(fileUrl(basePath, folderId, name), { method: 'GET', headers: authHeaders() });
  onUnauthorized(response);
  if (response.status !== 200) throw await errorOf(response);
  return response.blob();
}

/** Saves the file in the browser: its bytes as an object URL, through a temporary link. */
export async function downloadFile(basePath: string, folderId: string, name: string): Promise<void> {
  const blob = await fetchFile(basePath, folderId, name);
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = name;
  a.style.display = 'none';
  document.body.appendChild(a);
  try {
    a.click();
  } finally {
    a.remove();
    // After the click has handed the URL to the download.
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }
}

/** Renames a file and/or moves it to another folder of the workspace (409 when the target exists). */
export async function updateFile(
  basePath: string,
  folderId: string,
  name: string,
  patch: { name?: string; folderId?: string },
): Promise<void> {
  const body = patch.name === undefined ? patch : { ...patch, name: patch.name.trim() };
  const r = await send(fileUrl(basePath, folderId, name), 'PATCH', body);
  if (r.status !== 200) throw failure(r);
}

export async function deleteFile(basePath: string, folderId: string, name: string): Promise<void> {
  const r = await send(fileUrl(basePath, folderId, name), 'DELETE');
  if (r.status !== 204 && r.status !== 200) throw failure(r);
}

export function formatSize(bytes: number): string {
  const units = ['B', 'KB', 'MB', 'GB', 'TB'];
  let n = Math.max(0, bytes || 0);
  let i = 0;
  while (n >= 1024 && i < units.length - 1) {
    n /= 1024;
    i += 1;
  }
  return `${n.toFixed(i === 0 ? 0 : 1)} ${units[i]}`;
}

export function formatModified(modified: string | null): string {
  if (!modified) return '—';
  const d = new Date(modified);
  return Number.isNaN(d.getTime()) ? modified : d.toLocaleString();
}

/** Root folders first (`public`, then `private`), the rest by name. */
export function sortStorageRoots<T extends { name: string }>(roots: T[]): T[] {
  const rank = (n: string) => (n === 'public' ? 0 : n === 'private' ? 1 : 2);
  return [...roots].sort((a, b) => rank(a.name) - rank(b.name) || a.name.localeCompare(b.name));
}

// The Ozone monitor (`GET /v1/storage/monitor`, platform admins): the server
// samples the object store every `refreshSeconds` and keeps an hour of samples;
// the page asks for the ones after its last (`?since=`).

export const MONITOR_KEEP_MS = 60 * 60 * 1000;
export const MONITOR_DEFAULT_REFRESH_S = 1;

/** One reading of the store; a number is null when its source did not answer (the first sample's rates too). */
export type MonitorSample = {
  at: number;
  up: boolean;
  error: string | null;
  s3LatencyMs: number | null;
  s3Up: boolean | null;
  datanodes: number | null;
  healthyDatanodes: number | null;
  pipelines: number | null;
  containers: number | null;
  openContainers: number | null;
  missingContainers: number | null;
  underReplicated: number | null;
  capacity: number | null;
  used: number | null;
  remaining: number | null;
  committed: number | null;
  filesystemCapacity: number | null;
  filesystemUsed: number | null;
  volumes: number | null;
  buckets: number | null;
  keys: number | null;
  keysPendingDeletion: number | null;
  openKeys: number | null;
  bucketBytes: number | null;
  bucketKeys: number | null;
  writesPerMin: number | null;
  readsPerMin: number | null;
  deletesPerMin: number | null;
  listsPerMin: number | null;
  failuresPerMin: number | null;
};

export type MonitorDatanode = {
  uuid: string;
  hostname: string;
  state: string | null;
  opState: string | null;
  lastHeartbeat: number | null;
  storageReport: { capacity: number | null; used: number | null; remaining: number | null } | null;
  containers: number | null;
  openContainers: number | null;
  version: string | null;
};

export type MonitorSnapshot = {
  refreshSeconds: number;
  samples: MonitorSample[];
  datanodes: MonitorDatanode[];
};

export const monitorUrl = (basePath: string, since?: number | null) => `${base(basePath)}/v1/storage/monitor${since != null ? `?since=${since}` : ''}`;

/** The monitor's answer, or a StorageError with the status (503: monitor off, 403: not a platform admin). */
export async function fetchMonitor(basePath: string, since?: number | null): Promise<MonitorSnapshot> {
  const r = await send(monitorUrl(basePath, since), 'GET');
  if (r.status !== 200) throw failure(r);
  return {
    refreshSeconds: Number(r.body?.refreshSeconds) > 0 ? Number(r.body.refreshSeconds) : MONITOR_DEFAULT_REFRESH_S,
    samples: Array.isArray(r.body?.samples) ? r.body.samples : [],
    datanodes: Array.isArray(r.body?.datanodes) ? r.body.datanodes : [],
  };
}

/** The kept samples plus the new ones (none twice), the last hour only; the datanodes and refresh come from `next`. */
export function mergeMonitor(prev: MonitorSnapshot | null, next: MonitorSnapshot): MonitorSnapshot {
  if (!prev) return next;
  const last = prev.samples.length ? prev.samples[prev.samples.length - 1].at : -Infinity;
  const all = [...prev.samples, ...next.samples.filter((s) => s.at > last)];
  const newest = all.length ? all[all.length - 1].at : 0;
  return { ...next, samples: all.filter((s) => s.at > newest - MONITOR_KEEP_MS) };
}
