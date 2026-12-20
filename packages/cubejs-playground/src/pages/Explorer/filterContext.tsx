// The selections of a dashboard's filters, for the visuals they narrow. Outside a dashboard (the
// Explorer, thumbnails) there is none and queries go as they are.

import {
  createContext, ReactNode, useCallback, useContext, useMemo, useRef, useState,
} from 'react';

import { useLoader } from './sourceLoad';
import type { ChartSpec, Selection } from './dashboards';
import {
  ActiveFilter, activeFilters, applyFilters, joinKey, joinsToCheck, probeQuery,
} from './filters';
import type { CubeMeta } from './meta';
import { isFilter } from './visuals';

type Query = Record<string, any>;
type Value = {
  active: ActiveFilter[];
  selections: Record<string, Selection | undefined>;
  select: (id: string, selection: Selection | null) => void;
  // The query of the visual `chartId` with the filters that reach it (all but `except`), once the
  // server has said which cubes join; changes whenever the selections do.
  filtered: (query: Query, except?: string, chartId?: string) => Promise<Query>;
  // Whether a query on `cubes` joins the cube of `member`.
  joins: (cubes: string[], member: string) => Promise<boolean>;
};

const NONE: Value = {
  active: [], selections: {}, select: () => {}, filtered: (q) => Promise.resolve(q), joins: () => Promise.resolve(false),
};
const FilterContext = createContext<Value>(NONE);

export const useDashboardFilters = () => useContext(FilterContext);

/** Holds the filters' selections, each starting from its saved default. */
export function FilterProvider({
  charts, basePath, workspaceId, cubes, children,
}: { charts: ChartSpec[]; basePath: string; workspaceId: string; cubes: CubeMeta[] | null; children: ReactNode }) {
  const loader = useLoader(basePath, workspaceId);
  // Only what the viewer changed; the rest comes from the defaults.
  const [chosen, setChosen] = useState<Record<string, Selection | null>>({});
  const selections = useMemo(() => {
    const out: Record<string, Selection | undefined> = {};
    charts.filter((c) => isFilter(c.visual)).forEach((c) => {
      const own = chosen[c.id];
      out[c.id] = own === undefined ? (c.slicer?.defaults ?? undefined) : (own ?? undefined);
    });
    return out;
  }, [charts, chosen]);
  const activeNow = useMemo(() => activeFilters(charts, selections), [charts, selections]);
  // The same filters keep the same array: the visuals ask again only when a selection changes.
  const last = useRef<ActiveFilter[]>([]);
  const active = useMemo(() => {
    if (JSON.stringify(last.current) !== JSON.stringify(activeNow)) last.current = activeNow;
    return last.current;
  }, [activeNow]);
  const select = useCallback((id: string, selection: Selection | null) => setChosen((c) => ({ ...c, [id]: selection })), []);

  // The server's answer per pair of (query cubes, filter cube), for this workspace.
  const probes = useRef(new Map<string, Promise<boolean>>());
  const answers = useRef(new Map<string, boolean>());
  const memberOf = useCallback((cube: string) => {
    const c = cubes?.find((x) => x.name === cube);
    const d = c?.dimensions[0] ?? c?.timeDimensions[0];
    if (d) return { name: d.name, measure: false };
    return c?.measures[0] ? { name: c.measures[0].name, measure: true } : undefined;
  }, [cubes]);
  const joins = useCallback((qc: string[], member: string) => {
    const cube = member.split('.')[0];
    if (qc.includes(cube)) return Promise.resolve(true);
    const key = joinKey(qc, cube);
    let p = probes.current.get(key);
    if (!p) {
      const probe = probeQuery(qc, member, memberOf);
      p = probe
        ? loader(probe).then(() => true, () => false)
        : Promise.resolve(false);
      p.then((ok) => answers.current.set(key, ok));
      probes.current.set(key, p);
    }
    return p;
  }, [loader, memberOf]);
  const filtered = useCallback(async (query: Query, except?: string, chartId?: string) => {
    const checks = joinsToCheck(query, active, cubes, except, chartId);
    await Promise.all(checks.map((c) => joins(c.cubes, c.member)));
    return applyFilters(query, active, cubes, except, (qc, cube) => answers.current.get(joinKey(qc, cube)) === true, chartId);
  }, [active, cubes, joins]);

  const value = useMemo(() => ({
    active, selections, select, filtered, joins,
  }), [active, selections, select, filtered, joins]);
  return <FilterContext.Provider value={value}>{children}</FilterContext.Provider>;
}
