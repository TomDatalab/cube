// What the forms offer besides the columns: the connections the user may
// read and write, and the folders and files of the workspace's Storage.

import { useCallback, useEffect, useRef, useState } from 'react';

import { getWorkspace } from '../../../shared/auth';
import { fetchSqlConnections, fetchSqlTables } from '../../Explorer/sqlRunner';
import type { TableChoice, TableList } from './FieldControl';
import { listFiles, listStorageFolders } from '../../Storage/storageApi';

const MAX_FOLDERS_LISTED = 40;

type FolderRef = { id: string; path: string };

export function useFormSources(basePath: string) {
  const [connections, setConnections] = useState<string[]>([]);
  const [folders, setFolders] = useState<FolderRef[]>([]);
  const [files, setFiles] = useState<string[]>([]);
  const filesAsked = useRef(false);
  // The tables of each connection, asked once when a table field shows it.
  const [tables, setTables] = useState<Record<string, TableList>>({});
  const tablesAsked = useRef(new Set<string>());

  useEffect(() => {
    let live = true;
    fetchSqlConnections(basePath)
      .then((c) => live && setConnections(c.connections.map((x) => x.name)))
      .catch(() => undefined);
    const workspace = getWorkspace();
    if (workspace) {
      listStorageFolders(basePath, workspace)
        .then((all) => {
          const byId = new Map(all.map((f) => [f.id, f]));
          const pathOf = (id: string, seen = new Set<string>()): string => {
            const f = byId.get(id);
            if (!f || seen.has(id)) {
              return '';
            }
            seen.add(id);
            const parent = f.parentId ? pathOf(f.parentId, seen) : '';
            return parent ? `${parent}/${f.name}` : f.name;
          };
          if (live) {
            setFolders(all.map((f) => ({ id: f.id, path: pathOf(f.id) })).sort((a, b) => a.path.localeCompare(b.path)));
          }
        })
        .catch(() => undefined);
    }
    return () => {
      live = false;
    };
  }, [basePath]);

  const loadFiles = useCallback(() => {
    if (filesAsked.current || !folders.length) {
      return;
    }
    filesAsked.current = true;
    Promise.all(folders.slice(0, MAX_FOLDERS_LISTED).map((f) => listFiles(basePath, f.id)
      .then((list) => list.map((x) => `${f.path}/${x.name}`))
      .catch(() => [] as string[])))
      .then((all) => setFiles(all.flat().sort()));
  }, [basePath, folders]);

  const loadTables = useCallback((connection: string, again?: boolean) => {
    if (!connection || (tablesAsked.current.has(connection) && !again)) {
      return;
    }
    tablesAsked.current.add(connection);
    setTables((t) => ({ ...t, [connection]: { loading: true, tables: t[connection]?.tables ?? [] } }));
    fetchSqlTables(basePath, connection, getWorkspace() ?? undefined)
      .then((r) => {
        const list: TableChoice[] = r.tables
          .map((t) => ({
            name: t.table,
            columns: t.columns.length,
            modeled: t.modeled !== false,
            unavailable: t.unavailable,
          }))
          .sort((a, b) => a.name.localeCompare(b.name));
        setTables((t) => ({ ...t, [connection]: { loading: false, tables: list, error: r.schemaError ?? undefined } }));
      })
      .catch((e: Error) => {
        setTables((t) => ({ ...t, [connection]: { loading: false, tables: [], error: e.message } }));
      });
  }, [basePath]);

  return {
    connections, folders: folders.map((f) => f.path), files, loadFiles, tables, loadTables,
  };
}
