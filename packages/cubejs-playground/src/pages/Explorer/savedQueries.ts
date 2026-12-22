// The statements of the SQL runner of one connection, saved for the user as they write
// (`/v1/sql-queries`): an edit is saved SAVE_DELAY_MS after the last keystroke, the first
// one of a new statement creates it. Without the server's store (RBAC off) the draft
// stays in this browser, as before. Kept out of React so the saving can be tested alone.

import type { ApiError, SavedSqlQuery } from './sqlRunner';

export const SAVE_DELAY_MS = 800;

export type SaveStatus = 'idle' | 'saving' | 'saved' | 'error';

export type SavedState = {
  loading: boolean;
  // false: the server keeps no statements, the draft lives in this browser.
  available: boolean;
  queries: SavedSqlQuery[];
  // The statement in the editor; null for a new one, created at its first save.
  currentId: string | null;
  sql: string;
  status: SaveStatus;
  error: string | null;
};

export type SavedQueriesApi = {
  list: (connection: string) => Promise<SavedSqlQuery[]>;
  create: (query: { connection: string; name: string; sql: string }) => Promise<SavedSqlQuery>;
  update: (id: string, change: { name?: string; sql?: string }) => Promise<SavedSqlQuery>;
  remove: (id: string) => Promise<void>;
};

// The draft of a connection in this browser: the one place it was kept before the server
// saved statements, and still the place without it.
export const draftKey = (connection: string) => `cubePlayground.sqlRunner.${connection}`;
// The statement last open on a connection.
export const currentKey = (connection: string) => `cubePlayground.sqlRunner.${connection}.current`;

const byRecent = (a: SavedSqlQuery, b: SavedSqlQuery) => b.updatedAt.localeCompare(a.updatedAt) || a.name.localeCompare(b.name);

// "Query N", N one past the highest in use.
export function nextName(queries: SavedSqlQuery[]): string {
  const highest = queries.reduce((n, q) => {
    const m = /^Query (\d+)$/.exec(q.name);
    return m ? Math.max(n, Number(m[1])) : n;
  }, 0);
  return `Query ${highest + 1}`;
}

export class SavedQueries {
  private state: SavedState = {
    loading: true,
    available: false,
    queries: [],
    currentId: null,
    sql: '',
    status: 'idle',
    error: null,
  };

  private listeners = new Set<(state: SavedState) => void>();

  // What the server holds for the current statement.
  private savedSql = '';

  private timer: ReturnType<typeof setTimeout> | null = null;

  private inflight: Promise<void> | null = null;

  constructor(
    private readonly api: SavedQueriesApi,
    readonly connection: string,
    private readonly storage: Storage | null,
    private readonly delay = SAVE_DELAY_MS,
  ) {}

  getState(): SavedState {
    return this.state;
  }

  subscribe(listener: (state: SavedState) => void): () => void {
    this.listeners.add(listener);
    return () => this.listeners.delete(listener);
  }

  private set(change: Partial<SavedState>) {
    this.state = { ...this.state, ...change };
    this.listeners.forEach((listener) => listener(this.state));
  }

  private read(key: string): string | null {
    try {
      return this.storage?.getItem(key) ?? null;
    } catch {
      return null;
    }
  }

  private write(key: string, value: string | null) {
    try {
      if (value === null) {
        this.storage?.removeItem(key);
      } else {
        this.storage?.setItem(key, value);
      }
    } catch {
      // storage blocked: nothing kept in this browser
    }
  }

  private open(query: SavedSqlQuery | null) {
    this.savedSql = query?.sql ?? '';
    this.write(currentKey(this.connection), query?.id ?? null);
    this.set({
      currentId: query?.id ?? null, sql: query?.sql ?? '', status: query ? 'saved' : 'idle', error: null,
    });
  }

  private upsert(query: SavedSqlQuery) {
    const queries = [query, ...this.state.queries.filter((q) => q.id !== query.id)].sort(byRecent);
    this.set({ queries });
  }

  // The user's statements of the connection, the one last open in the editor. A draft
  // from before the server saved statements becomes the first.
  async load(): Promise<void> {
    let queries: SavedSqlQuery[];
    try {
      queries = await this.api.list(this.connection);
    } catch (e) {
      const error = e as ApiError;
      this.set({
        loading: false,
        available: false,
        sql: this.read(draftKey(this.connection)) ?? '',
        // 404: no store on this server, not a failure worth showing.
        error: error.status === 404 ? null : `Saved queries are unavailable: ${error.message}`,
      });
      return;
    }
    this.set({ available: true, queries: [...queries].sort(byRecent) });
    const draft = this.read(draftKey(this.connection));
    if (!queries.length && draft?.trim()) {
      try {
        const migrated = await this.api.create({ connection: this.connection, name: nextName([]), sql: draft });
        this.write(draftKey(this.connection), null);
        this.upsert(migrated);
      } catch {
        // kept in this browser: tried again next time
      }
    }
    const remembered = this.read(currentKey(this.connection));
    const current = this.state.queries.find((q) => q.id === remembered) ?? this.state.queries[0] ?? null;
    this.open(current);
    this.set({ loading: false });
  }

  private dirty(): boolean {
    if (!this.state.available) {
      return false;
    }
    return this.state.currentId ? this.state.sql !== this.savedSql : this.state.sql.trim() !== '';
  }

  edit(sql: string) {
    this.set({ sql });
    if (!this.state.available) {
      this.write(draftKey(this.connection), sql);
      return;
    }
    this.schedule();
  }

  private schedule() {
    if (this.timer) {
      clearTimeout(this.timer);
    }
    this.timer = setTimeout(() => {
      this.timer = null;
      void this.save();
    }, this.delay);
  }

  private async save(): Promise<void> {
    if (this.inflight) {
      await this.inflight;
      return this.dirty() ? this.save() : undefined;
    }
    if (!this.dirty()) {
      return undefined;
    }
    const text = this.state.sql;
    const id = this.state.currentId;
    this.set({ status: 'saving', error: null });
    let failed = false;
    this.inflight = (async () => {
      try {
        const saved = id
          ? await this.api.update(id, { sql: text })
          : await this.api.create({ connection: this.connection, name: nextName(this.state.queries), sql: text });
        this.savedSql = text;
        if (!id) {
          this.write(currentKey(this.connection), saved.id);
          this.set({ currentId: saved.id });
        }
        this.upsert(saved);
        this.set({ status: this.dirty() ? 'saving' : 'saved' });
      } catch (e) {
        const error = e as ApiError;
        if (id && error.status === 404) {
          // deleted elsewhere: saved again as a new statement
          this.savedSql = '';
          this.set({ queries: this.state.queries.filter((q) => q.id !== id), currentId: null });
          return;
        }
        failed = true;
        this.set({ status: 'error', error: `Not saved: ${error.message}` });
      }
    })();
    try {
      await this.inflight;
    } finally {
      this.inflight = null;
    }
    // an edit while saving, or a statement deleted elsewhere; a failure waits for the next edit
    return !failed && this.dirty() ? this.save() : undefined;
  }

  // Saves now what is waiting to be saved.
  async flush(): Promise<void> {
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    await this.save();
  }

  async select(id: string): Promise<void> {
    if (id === this.state.currentId) {
      return;
    }
    await this.flush();
    this.open(this.state.queries.find((q) => q.id === id) ?? null);
  }

  // An empty editor: the statement is created as it is written.
  async newQuery(): Promise<void> {
    await this.flush();
    this.open(null);
  }

  async rename(id: string, name: string): Promise<void> {
    const trimmed = name.trim();
    if (!trimmed || this.state.queries.find((q) => q.id === id)?.name === trimmed) {
      return;
    }
    try {
      this.upsert(await this.api.update(id, { name: trimmed }));
      this.set({ error: null });
    } catch (e) {
      this.set({ error: `Not renamed: ${(e as Error).message}` });
    }
  }

  async remove(id: string): Promise<void> {
    await this.flush();
    try {
      await this.api.remove(id);
    } catch (e) {
      if ((e as ApiError).status !== 404) {
        this.set({ error: `Not deleted: ${(e as Error).message}` });
        return;
      }
    }
    this.set({ queries: this.state.queries.filter((q) => q.id !== id), error: null });
    if (this.state.currentId === id) {
      this.open(this.state.queries[0] ?? null);
    }
  }

  // Stops listening; what is pending is still saved.
  dispose(): Promise<void> {
    this.listeners.clear();
    return this.flush();
  }
}
