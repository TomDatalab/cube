import { describe, expect, it } from 'vitest';

import {
  MAP_QUERY_LIMIT, newChart, pathQuery, QUERY_LIMIT, toCubeQuery,
} from '../pages/Explorer/dashboards';
import {
  boundsOf, bubbleRadius, filledFeatures, normalizeName, pointFeatures, rampColor, routeLines,
} from '../pages/Explorer/maps';
import world from '../pages/Explorer/geo/world.json';
import brazil from '../pages/Explorer/geo/brazil.json';

const look = {
  kind: (f: string) => (/total|count|lat|lng/.test(f) ? 'measure' : 'dimension') as any,
  title: (f: string) => f.split('.').pop()!,
  type: (f: string) => (/total|count|lat|lng/.test(f) ? 'number' : 'string'),
};
const filled = (location: string) => ({ ...newChart('filledMap', {}, []), wells: { axis: [location], values: ['O.total'] } });

describe('the boundaries shipped with the Playground', () => {
  it('has the countries and the 27 Brazilian states, with names to match', () => {
    expect(world.features.length).toBeGreaterThan(170);
    expect(brazil.features).toHaveLength(27);
    const br = world.features.find((f: any) => f.properties.id === 'BRA')!;
    expect(br.properties.names).toEqual(expect.arrayContaining(['Brazil', 'Brasil', 'BR', 'BRA']));
    const sp = brazil.features.find((f: any) => f.properties.id === 'SP')!;
    expect(sp.properties).toMatchObject({ name: 'São Paulo', region: 'Sudeste' });
  });
});

describe('filled map', () => {
  it('matches names whatever their accents and case', () => {
    expect(normalizeName('  São   PAULO ')).toBe('sao paulo');
    expect(normalizeName('Centro-Oeste')).toBe('centro oeste');
  });

  it('colors countries by English or Portuguese name and ISO code, and lists what did not match', () => {
    const rows = [
      { 'O.country': 'Brazil', 'O.total': '30' },
      { 'O.country': 'Alemanha', 'O.total': '10' },
      { 'O.country': 'USA', 'O.total': '20' },
      { 'O.country': 'Atlantis', 'O.total': '5' },
    ];
    const out = filledFeatures(rows as any, filled('O.country'), look, { world, brazil } as any, 'auto', '#2f5597', '#dddddd');
    expect(out.scope).toBe('world');
    const by = (id: string) => out.features.features.find((f: any) => f.properties.id === id)!.properties;
    expect(by('BRA')).toMatchObject({ value: 30, label: 'Brazil' });
    expect(by('DEU')).toMatchObject({ value: 10, label: 'Alemanha' });
    expect(by('USA')).toMatchObject({ value: 20 });
    expect(by('FRA')).toMatchObject({ value: null, fill: '#dddddd' });
    expect(out.unmatched).toEqual(['Atlantis']);
    // Darker for more.
    expect(by('BRA').fill).not.toBe(by('DEU').fill);
  });

  it('picks Brazil for states and regions, a region coloring each of its states', () => {
    const states = filledFeatures([{ 'O.uf': 'SP', 'O.total': '9' }, { 'O.uf': 'Rio de Janeiro', 'O.total': '4' }] as any, filled('O.uf'), look, { world, brazil } as any, 'auto', '#2f5597', '#ddd');
    expect(states.scope).toBe('brazil');
    expect(states.features.features.find((f: any) => f.properties.id === 'SP')!.properties.value).toBe(9);
    const regions = filledFeatures([{ 'O.reg': 'Sul', 'O.total': '7' }, { 'O.reg': 'Nordeste', 'O.total': '3' }] as any, filled('O.reg'), look, { world, brazil } as any, 'auto', '#2f5597', '#ddd');
    expect(regions.scope).toBe('brazil');
    const sul = regions.features.features.filter((f: any) => f.properties.region === 'Sul');
    expect(sul.map((f: any) => f.properties.value)).toEqual([7, 7, 7]);
    expect(sul[0].properties.label).toBe('Sul');
    // Forced to the world, the same rows match nothing.
    expect(filledFeatures([{ 'O.reg': 'Sul', 'O.total': '7' }] as any, filled('O.reg'), look, { world, brazil } as any, 'world', '#2f5597', '#ddd').unmatched).toEqual(['Sul']);
  });

  it('ramps from light to the palette color as the value grows', () => {
    const lo = rampColor(0, 0, 10, '#2f5597');
    const hi = rampColor(10, 0, 10, '#2f5597');
    expect(lo).not.toBe(hi);
    expect(rampColor(5, 5, 5, '#2f5597')).toBe(rampColor(10, 0, 10, '#2f5597'));
  });
});

describe('point map', () => {
  const chart = {
    ...newChart('pointMap', {}, []),
    wells: { latitude: ['O.lat'], longitude: ['O.lng'], size: ['O.count'], legend: ['O.kind'], details: ['O.name'] },
  };
  const rows = [
    { 'O.lat': '-22.9', 'O.lng': '-43.2', 'O.count': '10', 'O.kind': 'well', 'O.name': 'Rio' },
    { 'O.lat': '-23.5', 'O.lng': '-46.6', 'O.count': '40', 'O.kind': 'box', 'O.name': 'SP' },
    { 'O.lat': 'n/a', 'O.lng': '-46.6', 'O.count': '1', 'O.kind': 'box', 'O.name': 'bad' },
    { 'O.lat': '95', 'O.lng': '10', 'O.count': '1', 'O.kind': 'box', 'O.name': 'off the globe' },
  ];

  it('draws a point per row with valid coordinates, colored by legend, sized by the measure', () => {
    const { features, groups } = pointFeatures(rows as any, chart as any, look, ['#111111', '#222222'], 24);
    expect(features.features.map((f: any) => f.properties.label)).toEqual(['Rio', 'SP']);
    expect(groups).toEqual([{ name: 'well', color: '#111111' }, { name: 'box', color: '#222222' }]);
    const [rio, sp] = features.features.map((f: any) => f.properties);
    expect(sp.radius).toBe(24);
    expect(rio.radius).toBeLessThan(sp.radius);
    expect(rio.color).toBe('#111111');
    expect((features.features[0].geometry as any).coordinates).toEqual([-43.2, -22.9]);
  });

  it('frames the points, and sizes bubbles by area', () => {
    const { features } = pointFeatures(rows as any, chart as any, look, ['#111111'], 24);
    expect(boundsOf(features)).toEqual([[-46.6, -23.5], [-43.2, -22.9]]);
    expect(boundsOf({ type: 'FeatureCollection', features: [] } as any)).toBeNull();
    expect(bubbleRadius(100, 100, 24)).toBe(24);
    expect(bubbleRadius(25, 100, 24)).toBeCloseTo(4 + (24 - 4) * 0.5);
    expect(bubbleRadius(null, 100, 24)).toBe(6);
  });
});

describe('point map queries', () => {
  it('ask for up to the map limit, the other visuals for the usual one', () => {
    const kind = (f: string) => (f === 'O.count' ? 'measure' : 'dimension') as any;
    const map = { ...newChart('pointMap', {}, []), wells: { latitude: ['O.lat'], longitude: ['O.lng'] } };
    expect(toCubeQuery(map, kind)!.limit).toBe(MAP_QUERY_LIMIT);
    // As many points as the server serves in one query (its limit is 50,000 rows).
    expect(MAP_QUERY_LIMIT).toBe(50000);
    const column = { ...newChart('column', {}, []), wells: { axis: ['O.city'], values: ['O.count'] } };
    expect(toCubeQuery(column, kind)!.limit).toBe(QUERY_LIMIT);
  });
});

describe('routes, markers and popups', () => {
  const chart = {
    ...newChart('pointMap', {}, []),
    wells: {
      latitude: ['O.lat'], longitude: ['O.lng'], legend: ['O.basin'], route: ['O.route'], order: ['O.seq'],
      mark: ['O.fault'], popup: ['O.fault', 'O.loss'],
    },
  };
  const row = (route: string, seq: number, lat: number, lng: number, extra: Record<string, string | null> = {}) => ({
    'O.route': route, 'O.seq': String(seq), 'O.lat': String(lat), 'O.lng': String(lng), 'O.basin': route === 'A' ? 'Campos' : 'Santos',
    'O.fault': null, 'O.loss': null, ...extra,
  });
  // Out of order, as a query may return them.
  const rows = [
    row('A', 10, -22.0, -40.0), row('A', 2, -22.2, -40.2), row('A', 1, -22.3, -40.3),
    row('B', 1, -24.0, -43.0, { 'O.fault': 'rompimento', 'O.loss': '32.5' }), row('B', 2, -24.1, -42.9), row('C', 1, -25, -44),
  ];

  it('marks the points whose marker field is set, and gives each point its popup fields', () => {
    const { features } = pointFeatures(rows as any, chart as any, look, ['#111111', '#222222'], 24);
    const fault = features.features.find((f: any) => f.properties.mark)!;
    expect(fault.properties.mark).toBe('rompimento');
    expect(fault.properties.fields).toEqual([{ name: 'fault', value: 'rompimento' }, { name: 'loss', value: '32.5' }]);
    expect(features.features.filter((f: any) => f.properties.mark)).toHaveLength(1);
    // Fields without a value are left out of the popup.
    expect(features.features.find((f: any) => !f.properties.mark)!.properties.fields).toEqual([]);
  });

  it('joins the points of each route in order (numbers by value), colored by its legend', () => {
    const { features } = pointFeatures(rows as any, chart as any, look, ['#111111', '#222222'], 24);
    const lines = routeLines(features);
    expect(lines.map((l) => l.name)).toEqual(['A', 'B']);
    expect(lines[0].coordinates).toEqual([[-40.3, -22.3], [-40.2, -22.2], [-40.0, -22.0]]);
    expect(lines[0].color).toBe('#111111');
    expect(lines[1].color).toBe('#222222');
    // Its legend's group and its length along the path (great-circle, km).
    expect(lines[0].group).toBe('Campos');
    expect(lines[0].km).toBeGreaterThan(40);
    expect(lines[0].km).toBeLessThan(50);
    // A route of one point draws no line.
    expect(lines.find((l) => l.name === 'C')).toBeUndefined();
  });

  it('draws no route without a route field', () => {
    const { features } = pointFeatures(rows as any, { ...chart, wells: { ...chart.wells, route: [] } } as any, look, ['#111111'], 24);
    expect(routeLines(features)).toEqual([]);
  });
});

describe('the route layer of a point map', () => {
  const kind = (f: string) => (f.endsWith('count') ? 'measure' : 'dimension') as any;
  const chart = {
    ...newChart('pointMap', {}, []),
    wells: {
      latitude: ['E.lat'], longitude: ['E.lng'], legend: ['E.group'],
      pathLatitude: ['P.lat'], pathLongitude: ['P.lng'], pathRoute: ['P.route'], pathOrder: ['P.seq'],
    },
    time: { granularity: 'day', dateRange: 'Last 30 days', filter: 'E.at' },
  } as any;

  it('keeps its fields out of the chart\'s own query', () => {
    const q = toCubeQuery(chart, kind)!;
    expect(q.dimensions).toEqual(['E.lat', 'E.lng', 'E.group']);
  });

  it('asks for the paths on their own, whatever the chart\'s period', () => {
    expect(pathQuery(chart, kind)).toEqual({ dimensions: ['P.lat', 'P.lng', 'P.route', 'P.seq'], limit: MAP_QUERY_LIMIT });
    expect(pathQuery({ ...chart, wells: { ...chart.wells, pathRoute: [] } }, kind)).toBeNull();
    expect(pathQuery({ ...newChart('column', {}, []), wells: chart.wells } as any, kind)).toBeNull();
  });
});
