// The previews of the editor: the rows a node puts out (the bottom panel) and
// the columns that reach a node's input (its form's column pickers). Each is
// asked once per what feeds the node (see `previewKey`), so editing one node
// does not ask again for the others.

import {
  useCallback, useEffect, useMemo, useRef, useState,
} from 'react';

import { previewPipeline } from '../api';
import { previewKey, upstreamOf } from '../graph';
import type { PipelineDefinition, PreviewAnswer, PipelineKind } from '../types';

export type PreviewCache = {
  get: (def: PipelineDefinition, node: string, limit: number, force?: boolean) => Promise<PreviewAnswer>;
  peek: (def: PipelineDefinition, node: string, limit: number) => PreviewAnswer | undefined;
};

export function usePreviewCache(basePath: string, of?: { pipeline?: string; kind?: PipelineKind }): PreviewCache {
  const pending = useRef(new Map<string, Promise<PreviewAnswer>>());
  const done = useRef(new Map<string, PreviewAnswer>());
  return useMemo<PreviewCache>(() => ({
    get: (def, node, limit, force) => {
      const key = `${limit}:${previewKey(def, node)}`;
      if (!force && pending.current.has(key)) {
        return pending.current.get(key)!;
      }
      const params = Object.fromEntries(def.parameters.map((p) => [p.name, p.default]));
      const promise = previewPipeline(basePath, def, node, limit, params, of).then((answer) => {
        done.current.set(key, answer);
        return answer;
      });
      // a failure is asked again next time
      promise.catch(() => pending.current.delete(key));
      pending.current.set(key, promise);
      return promise;
    },
    peek: (def, node, limit) => done.current.get(`${limit}:${previewKey(def, node)}`),
  }), [basePath, of?.pipeline, of?.kind]);
}

export type PreviewState = {
  loading: boolean;
  data: PreviewAnswer | null;
  error: string | null;
  refresh: () => void;
};

export function useNodePreview(
  cache: PreviewCache,
  def: PipelineDefinition,
  node: string | null,
  enabled: boolean,
  limit = 100,
): PreviewState {
  const key = node ? previewKey(def, node) : '';
  const [state, setState] = useState<{ key: string; data: PreviewAnswer | null; error: string | null; loading: boolean }>({
    key: '', data: null, error: null, loading: false,
  });
  const [tick, setTick] = useState(0);
  const defRef = useRef(def);
  defRef.current = def;

  useEffect(() => {
    if (!node || !enabled) {
      return undefined;
    }
    let live = true;
    const cached = cache.peek(defRef.current, node, limit);
    setState({ key, data: cached ?? null, error: null, loading: !cached || tick > 0 });
    // debounce: typing in a form changes the key at each key stroke
    const timer = setTimeout(() => {
      cache.get(defRef.current, node, limit, tick > 0)
        .then((data) => live && setState({
          key, data, error: null, loading: false,
        }))
        .catch((e) => live && setState({
          key, data: null, error: e?.message ?? 'The preview failed', loading: false,
        }));
    }, cached && !tick ? 0 : 400);
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [cache, key, node, enabled, limit, tick]);

  const refresh = useCallback(() => setTick((t) => t + 1), []);
  const current = state.key === key;
  return {
    loading: current ? state.loading : !!(node && enabled),
    data: current ? state.data : null,
    error: current ? state.error : null,
    refresh,
  };
}

/**
 * The columns reaching each input port of `node`, from the preview of what
 * feeds it (null: not known yet). Previews of 1 row are enough for names.
 */
export function useInputColumns(cache: PreviewCache, def: PipelineDefinition, node: string | null): (port: string) => string[] | null {
  const [columns, setColumns] = useState<Record<string, string[] | null>>({});
  const feeds = useMemo(() => {
    if (!node) {
      return [] as { port: string; from: string; key: string }[];
    }
    const ports = [...new Set(def.edges.filter((e) => e.to === node).map((e) => e.toPort))];
    return ports.flatMap((port) => upstreamOf(def, node, port).slice(0, 1).map((u) => ({ port, from: u.node, key: previewKey(def, u.node) })));
  }, [def, node]);
  const signature = feeds.map((f) => `${f.port}=${f.key}`).join('|');
  const defRef = useRef(def);
  defRef.current = def;

  useEffect(() => {
    let live = true;
    setColumns({});
    const timer = setTimeout(() => {
      feeds.forEach((f) => {
        cache.get(defRef.current, f.from, 1)
          .then((answer) => live && setColumns((c) => ({ ...c, [f.port]: answer.columns.map((x) => x.name) })))
          .catch(() => live && setColumns((c) => ({ ...c, [f.port]: null })));
      });
    }, 300);
    return () => {
      live = false;
      clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cache, signature]);

  return useCallback((port: string) => columns[port] ?? null, [columns]);
}
