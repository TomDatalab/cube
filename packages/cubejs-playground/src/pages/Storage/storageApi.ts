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
