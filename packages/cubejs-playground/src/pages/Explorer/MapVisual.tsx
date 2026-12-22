// The map visuals, on mapcn's MapLibre map: a filled map (countries or Brazil's states colored by
// a measure) and a point map (a circle per row). Loaded on demand, with the boundaries, only when a
// dashboard has a map.

import {
  RefObject, useEffect, useId, useMemo, useRef, useState,
} from 'react';
import type { FeatureCollection, Point } from 'geojson';
import type { RequestTransformFunction } from 'maplibre-gl';

import {
  Map, MapClusterLayer, MapControls, MapGeoJSON, MapMarker, MapPopup, MapRoute, MarkerContent, useMap,
} from '@/components/ui/map';

import {
  DASHBOARD_COLORS, DASHBOARD_PALETTES, readablePalette, shade,
} from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import { Row } from '../Schema/preview';
import { ChartSpec, pathQuery, subQuery } from './dashboards';
import {
  boundsOf, Boundaries, closeRing, filledFeatures, framePadding, iconLegend, MapMark, mapMarks, PointProps, pointFeatures, PopupField, routeLines,
} from './maps';
import type { RouteLine, SubPoint } from './maps';
import { frameWithSubs, showSubPoints, subLinks, subPoints } from './maps';
import { AssetIconView, WellheadGlyph } from './assetIcons';
import type { Lookup } from './shape';
import {
  Basemap, BasemapProps, basemapStyle, MAP_OVERLAYS, MapOverlay, overlayTiles,
} from './basemaps';
import { usePlaygroundContext } from '../../hooks';
import { authHeaders } from '../../shared/auth';
import { MapLayerSwitcher, Overlay } from './MapLayerSwitcher';

let boundaries: Promise<Boundaries> | null = null;
/** The countries and Brazil's states, fetched once (a chunk of their own). */
function loadBoundaries(): Promise<Boundaries> {
  boundaries ??= Promise.all([import('./geo/world.json'), import('./geo/brazil.json')])
    .then(([w, b]) => ({ world: (w as any).default ?? w, brazil: (b as any).default ?? b }));
  return boundaries;
}

// What each region shows first.
const VIEWS = {
  world: { center: [10, 20] as [number, number], zoom: 0.6 },
  brazil: { bounds: [[-74, -34], [-34, 5.5]] as [[number, number], [number, number]] },
};

type Tip = { x: number; y: number; title: string; text: string } | null;

function Tooltip({ tip }: { tip: Tip }) {
  if (!tip) return null;
  return (
    <div
      className="tw:pointer-events-none tw:absolute tw:z-10 tw:rounded-md tw:border tw:border-border tw:bg-popover tw:px-2 tw:py-1 tw:text-xs tw:text-popover-foreground tw:shadow"
      style={{ left: tip.x + 12, top: tip.y + 12 }}
      data-testid="map-tooltip"
    >
      <div className="tw:font-medium">{tip.title}</div>
      {tip.text ? <div className="tw:tabular-nums">{tip.text}</div> : null}
    </div>
  );
}

/** The basemap's attribution (OpenStreetMap and CARTO, which their licenses require while their
 * tiles show) as just its "i" button: MapLibre opens a compact one at first, this closes it. */
function CollapsedAttribution() {
  const { map, isLoaded } = useMap();
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    const close = () => map.getContainer().querySelectorAll('.maplibregl-ctrl-attrib.maplibregl-compact-show')
      .forEach((el) => el.classList.remove('maplibregl-compact-show'));
    close();
    // MapLibre opens it again once the style's sources load.
    map.once('idle', close);
    return () => { map.off('idle', close); };
  }, [map, isLoaded]);
  return null;
}

/** A layer laid over the basemap (labels, a basemap blended in, ANEEL's or ANM's data), always under
 * the map's own data: before the first layer drawn from GeoJSON, the source every data layer uses.
 * Re-added after a basemap change; its opacity changes in place. */
function RasterOverlay({ overlay, opacity, basePath }: { overlay: MapOverlay; opacity: number; basePath: string }) {
  const { map, isLoaded } = useMap();
  const id = `overlay-${overlay.key}`;
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    if (!map.getSource(id)) {
      map.addSource(id, {
        type: 'raster',
        tiles: overlayTiles(overlay, basePath),
        tileSize: 256,
        attribution: overlay.attribution,
        maxzoom: overlay.maxzoom,
        ...(overlay.minzoom ? { minzoom: overlay.minzoom } : {}),
      });
    }
    const data = map.getStyle().layers.find((l: any) => l.source && (map.getSource(l.source) as any)?.type === 'geojson');
    if (!map.getLayer(id)) map.addLayer({ id, type: 'raster', source: id, paint: { 'raster-opacity': opacity } }, data?.id);
    return () => {
      if (map.getLayer(id)) map.removeLayer(id);
      if (map.getSource(id)) map.removeSource(id);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [map, isLoaded, id, overlay, basePath]);
  useEffect(() => {
    if (map?.getLayer(id)) map.setPaintProperty(id, 'raster-opacity', opacity);
  }, [map, id, opacity]);
  // A mark for the tests (MapLibre draws the tiles).
  return <span hidden data-testid={`map-overlay-layer-${overlay.key}`} data-opacity={opacity} />;
}

const FIELD_DIMENSIONS = ['unit_name', 'latitude', 'longitude', 'location', 'status', 'operator', 'fuel_type', 'country'];

/** A layer drawn from a cube of the model (GEM's oil and gas fields): its points, colored by
 * offshore, onshore or unknown, with a tooltip. Read once per map. */
function ModelOverlay({
  overlay, opacity, load, palette, stroke, onTip,
}: {
  overlay: MapOverlay; opacity: number; load: NonNullable<MapVisualProps['load']>; palette: readonly string[]; stroke: string; onTip: (t: Tip) => void;
}) {
  const cube = overlay.cube!;
  const [rows, setRows] = useState<Row[] | null>(null);
  useEffect(() => {
    let live = true;
    const dimensions = FIELD_DIMENSIONS.map((d) => `${cube}.${d}`);
    load({ dimensions, limit: 50000 }).then((r) => live && setRows(r), () => live && setRows([]));
    return () => { live = false; };
  }, [cube, load]);
  const data = useMemo(() => {
    const at = (r: Row, d: string) => r[`${cube}.${d}`];
    const features: FeatureCollection<Point, PointProps>['features'] = [];
    (rows ?? []).forEach((r) => {
      const lat = Number(at(r, 'latitude'));
      const lng = Number(at(r, 'longitude'));
      if (at(r, 'latitude') == null || at(r, 'longitude') == null || !Number.isFinite(lat) || !Number.isFinite(lng)) return;
      const where = String(at(r, 'location') ?? '');
      const color = where === 'offshore' ? palette[0] : where === 'onshore' ? palette[1 % palette.length] : palette[2 % palette.length];
      const text = [where, at(r, 'fuel_type'), at(r, 'status'), at(r, 'operator'), at(r, 'country')].filter((v) => v != null && v !== '').join(' · ');
      features.push({
        type: 'Feature',
        geometry: { type: 'Point', coordinates: [lng, lat] },
        properties: {
          label: String(at(r, 'unit_name') ?? ''), group: '', color, radius: 5, size: null, text, index: -1, route: '', order: 0, mark: '', fields: [], icon: '', category: '', name: '', cluster: '',
        },
      });
    });
    return { type: 'FeatureCollection' as const, features };
  }, [rows, cube, palette]);
  return (
    <>
      {data.features.length ? <Circles data={data} onTip={onTip} onPick={() => undefined} stroke={stroke} opacity={opacity} /> : null}
      <span hidden data-testid={`map-overlay-layer-${overlay.key}`} data-points={data.features.length} data-opacity={opacity} />
    </>
  );
}

/** MapLibre's requests to this server's map layers carry the login, as every other call does. */
function withLogin(basePath: string): RequestTransformFunction {
  const prefix = `${basePath.replace(/\/$/, '')}/v1/map-layers/`;
  return (url: string) => {
    const path = url.startsWith('http') ? new URL(url).pathname : url;
    return path.startsWith(prefix) ? { url, headers: authHeaders() as Record<string, string> } : { url };
  };
}

/** Frames the map on a box once it is loaded, and again when the box changes. */
function Frame({ bounds, icons = false, inset = 0 }: { bounds: [[number, number], [number, number]] | null; icons?: boolean; inset?: number }) {
  const { map, isLoaded } = useMap();
  const key = JSON.stringify(bounds);
  useEffect(() => {
    if (!map || !isLoaded || !bounds) return;
    const [[w, s], [e, n]] = bounds;
    // A single point gets a box around it.
    const pad = w === e && s === n ? 0.5 : 0;
    const covered = (map.getContainer().clientWidth * inset) / 100;
    map.fitBounds([[w - pad, s - pad], [e + pad, n + pad]], { padding: framePadding(icons, covered), maxZoom: 12, duration: 0 });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [map, isLoaded, key, icons, inset]);
  return null;
}

/** Circles sized and colored per point (MapLibre data-driven paint), with a hover tooltip. */
function Circles({
  data, onTip, onPick, stroke, opacity = 0.8,
}: { data: FeatureCollection<Point, PointProps>; onTip: (t: Tip) => void; onPick: (index: number) => void; stroke: string; opacity?: number }) {
  const { map, isLoaded } = useMap();
  const id = `points-${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    map.addSource(id, { type: 'geojson', data });
    map.addLayer({
      id,
      type: 'circle',
      source: id,
      paint: {
        // The point's own radius at a close zoom, a third of it for the whole country: many
        // points must not hide the routes under them.
        'circle-radius': ['interpolate', ['linear'], ['zoom'],
          2, ['*', ['get', 'radius'], 0.33], 6, ['*', ['get', 'radius'], 0.66], 9, ['get', 'radius']],
        'circle-color': ['get', 'color'],
        'circle-opacity': opacity,
        'circle-stroke-color': stroke,
        'circle-stroke-width': ['interpolate', ['linear'], ['zoom'], 3, 0, 7, 1],
      },
    });
    const move = (e: any) => {
      const p = e.features?.[0]?.properties as PointProps | undefined;
      map.getCanvas().style.cursor = p ? 'pointer' : '';
      onTip(p ? {
        x: e.point.x, y: e.point.y, title: p.label || p.group || 'Point', text: [p.group && p.label ? p.group : '', p.text].filter(Boolean).join(' · '),
      } : null);
    };
    const leave = () => {
      map.getCanvas().style.cursor = '';
      onTip(null);
    };
    const click = (e: any) => {
      const index = e.features?.[0]?.properties?.index;
      if (typeof index === 'number') onPick(index);
    };
    map.on('mousemove', id, move);
    map.on('mouseleave', id, leave);
    map.on('click', id, click);
    return () => {
      map.off('mousemove', id, move);
      map.off('mouseleave', id, leave);
      map.off('click', id, click);
      if (map.getLayer(id)) map.removeLayer(id);
      if (map.getSource(id)) map.removeSource(id);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [map, isLoaded, id, stroke]);
  useEffect(() => {
    const source: any = map?.getSource(id);
    source?.setData?.(data);
  }, [map, id, data]);
  useEffect(() => {
    if (map?.getLayer(id)) map.setPaintProperty(id, 'circle-opacity', opacity);
  }, [map, id, opacity]);
  return null;
}

type Popup = { longitude: number; latitude: number; title: string; fields: PopupField[] } | null;

/** A popup's body: its title and each field with its value. */
function PopupBody({ popup }: { popup: NonNullable<Popup> }) {
  return (
    <div className="tw:min-w-48 tw:max-w-72 tw:text-xs" data-testid="map-popup">
      <div className="tw:mb-1.5 tw:pr-5 tw:text-sm tw:font-semibold">{popup.title}</div>
      {popup.fields.length ? (
        <dl className="tw:m-0 tw:grid tw:grid-cols-[auto_1fr] tw:gap-x-3 tw:gap-y-0.5">
          {popup.fields.map((f) => (
            <div key={f.name} className="tw:contents">
              <dt className="tw:text-muted-foreground">{f.name}</dt>
              <dd className="tw:m-0 tw:break-words tw:tabular-nums">{f.value}</dd>
            </div>
          ))}
        </dl>
      ) : null}
    </div>
  );
}

/** The marked points (e.g. faults) as a layer above the routes: red dots that grow with the zoom,
 * so a map of the whole country still shows the cables under them; hover names, click opens. */
// A marker's radius by zoom, times `k` (MapLibre takes the zoom only at the top of an interpolate).
const markRadius = (k = 1): any => ['interpolate', ['linear'], ['zoom'], 2, 1.8 * k, 5, 3 * k, 8, 6 * k, 12, 9 * k];

function Markers({
  data, onTip, onPick, stroke, color, blink,
}: {
  data: FeatureCollection<Point, PointProps>; onTip: (t: Tip) => void; onPick: (index: number) => void; stroke: string; color: string;
  blink: boolean;
}) {
  const { map, isLoaded } = useMap();
  const id = `marks-${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  // Blinking: a halo under each marker grows and fades, over and over (not with reduced motion).
  useEffect(() => {
    if (!map || !isLoaded || !blink) return undefined;
    if (typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches) return undefined;
    const halo = `${id}-halo`;
    let frame = 0;
    const start = performance.now();
    const tick = (now: number) => {
      if (!map.getLayer(halo)) return;
      const t = ((now - start) % 1400) / 1400;
      map.setPaintProperty(halo, 'circle-radius', markRadius(1 + 2.2 * t));
      map.setPaintProperty(halo, 'circle-opacity', 0.55 * (1 - t));
      frame = requestAnimationFrame(tick);
    };
    const add = () => {
      if (!map.getSource(id) || map.getLayer(halo)) return;
      map.addLayer({ id: halo, type: 'circle', source: id, paint: { 'circle-color': color, 'circle-opacity': 0 } }, id);
      frame = requestAnimationFrame(tick);
    };
    // After the markers' own layer exists.
    const wait = setTimeout(add, 0);
    return () => {
      clearTimeout(wait);
      cancelAnimationFrame(frame);
      if (map.getLayer(halo)) map.removeLayer(halo);
    };
  }, [map, isLoaded, blink, id, color]);
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    map.addSource(id, { type: 'geojson', data });
    map.addLayer({
      id,
      type: 'circle',
      source: id,
      paint: {
        'circle-radius': markRadius(),
        'circle-color': color,
        'circle-stroke-color': stroke,
        'circle-stroke-width': ['interpolate', ['linear'], ['zoom'], 4, 0, 7, 1.5],
      },
    });
    const move = (e: any) => {
      const p = e.features?.[0]?.properties as PointProps | undefined;
      map.getCanvas().style.cursor = p ? 'pointer' : '';
      onTip(p ? { x: e.point.x, y: e.point.y, title: p.mark, text: p.route || p.label } : null);
    };
    const leave = () => {
      map.getCanvas().style.cursor = '';
      onTip(null);
    };
    const click = (e: any) => {
      const index = e.features?.[0]?.properties?.index;
      if (typeof index === 'number') onPick(index);
    };
    map.on('mousemove', id, move);
    map.on('mouseleave', id, leave);
    map.on('click', id, click);
    return () => {
      map.off('mousemove', id, move);
      map.off('mouseleave', id, leave);
      map.off('click', id, click);
      if (map.getLayer(`${id}-halo`)) map.removeLayer(`${id}-halo`);
      if (map.getLayer(id)) map.removeLayer(id);
      if (map.getSource(id)) map.removeSource(id);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [map, isLoaded, id, stroke, color]);
  useEffect(() => {
    const source: any = map?.getSource(id);
    source?.setData?.(data);
  }, [map, id, data]);
  return null;
}

/** The map's zoom, kept in step as it changes. */
function useZoom(): number {
  const { map, isLoaded } = useMap();
  const [zoom, setZoom] = useState(() => map?.getZoom() ?? 1);
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    const update = () => setZoom(map.getZoom());
    update();
    map.on('zoomend', update);
    return () => { map.off('zoomend', update); };
  }, [map, isLoaded]);
  return zoom;
}

/** The asset icons: a mark per point, or per group with its count while zoomed out (under
 * `clusterZoom`); the label under each. A group opens by zooming to its points; a point, its popup. */
function IconMarks({
  data, clusterZoom, onPick,
}: { data: FeatureCollection<Point, PointProps>; clusterZoom: number; onPick: (index: number) => void }) {
  const { map } = useMap();
  const zoom = useZoom();
  const marks = useMemo(() => mapMarks(data, zoom < clusterZoom), [data, zoom, clusterZoom]);
  const open = (m: MapMark) => {
    if (m.count === 1) {
      onPick(m.indexes[0]);
      return;
    }
    const pts = m.indexes.map((i) => data.features.find((f) => f.properties.index === i)!.geometry.coordinates as [number, number]);
    const xs = pts.map((p) => p[0]);
    const ys = pts.map((p) => p[1]);
    map?.fitBounds([[Math.min(...xs), Math.min(...ys)], [Math.max(...xs), Math.max(...ys)]], {
      padding: 80, maxZoom: Math.max(clusterZoom + 0.5, (map?.getZoom() ?? 0) + 1), duration: 600,
    });
  };
  return (
    <>
      {marks.map((m) => (
        <MapMarker key={m.key} longitude={m.longitude} latitude={m.latitude} anchor="bottom" onClick={() => open(m)}>
          <MarkerContent className="tw:flex tw:flex-col tw:items-center">
            <div className="tw:relative tw:drop-shadow-md" data-testid="map-icon" data-count={m.count}>
              <AssetIconView kind={m.icon} size={m.count > 1 ? 48 : 40} />
              {m.count > 1 ? (
                <span className="tw:absolute tw:-right-1.5 tw:-top-1.5 tw:flex tw:size-6 tw:items-center tw:justify-center tw:rounded-full tw:border-2 tw:border-white tw:bg-amber-400 tw:text-[11px] tw:font-bold tw:text-neutral-900 tw:shadow" data-testid="map-icon-count">
                  {m.count}
                </span>
              ) : null}
            </div>
            {m.title ? (
              <span className="tw:mt-0.5 tw:max-w-40 tw:truncate tw:rounded-full tw:bg-white/95 tw:px-2.5 tw:py-0.5 tw:text-[11px] tw:font-semibold tw:text-neutral-900 tw:shadow" data-testid="map-icon-label">
                {m.title}
              </span>
            ) : null}
          </MarkerContent>
        </MapMarker>
      ))}
    </>
  );
}

/** The secondary points (e.g. the wells of a unit): each with its icon and label, linked by a line
 * to its main point; shown from `minZoom` on, or always on a selection of a few main points. */
function SubMarks({
  subs, mains, minZoom,
}: { subs: SubPoint[]; mains: { name: string; longitude: number; latitude: number }[]; minZoom: number }) {
  const zoom = useZoom();
  const links = useMemo(() => subLinks(subs, mains), [subs, mains]);
  if (!subs.length || !showSubPoints(zoom, minZoom, mains.length)) return null;
  return (
    <>
      {links.map((l) => (
        <MapRoute key={`sub-${l.name}`} id={`sub-link-${l.name.replace(/[^a-zA-Z0-9-]/g, '')}`} coordinates={l.coordinates} color={DASHBOARD_COLORS.amber} width={2} opacity={0.95} />
      ))}
      {subs.map((p) => (
        <MapMarker key={`sub-${p.name}-${p.longitude}`} longitude={p.longitude} latitude={p.latitude} anchor="center">
          <MarkerContent className="tw:flex tw:flex-col tw:items-center tw:gap-1">
            <span className="tw:flex tw:size-8 tw:items-center tw:justify-center tw:rounded-full tw:border-2 tw:border-white tw:bg-emerald-700 tw:shadow-md" data-testid="map-sub-point">
              {p.icon === 'well' ? <WellheadGlyph size={18} className="tw:text-white" /> : <AssetIconView kind={p.icon} size={20} />}
            </span>
            {p.name ? (
              <span className="tw:rounded-full tw:bg-white/95 tw:px-2.5 tw:py-0.5 tw:text-[11px] tw:font-semibold tw:text-neutral-900 tw:shadow" data-testid="map-sub-label">{p.name}</span>
            ) : null}
          </MarkerContent>
        </MapMarker>
      ))}
    </>
  );
}

/** The route layer as outlines: each route a closed ring, dashed, lightly filled (e.g. fields). */
function Outlines({ lines, color, fill = 8 }: { lines: RouteLine[]; color: string; fill?: number }) {
  const { map, isLoaded } = useMap();
  const id = `outlines-${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
  const data = useMemo(() => ({
    type: 'FeatureCollection' as const,
    features: lines.filter((l) => l.coordinates.length > 2).map((l) => ({
      type: 'Feature' as const, properties: { name: l.name }, geometry: { type: 'Polygon' as const, coordinates: [closeRing(l.coordinates)] },
    })),
  }), [lines]);
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    map.addSource(id, { type: 'geojson', data });
    // A darker shade fills the area, so a filled field reads as a block on the map or the satellite.
    map.addLayer({ id: `${id}-fill`, type: 'fill', source: id, paint: { 'fill-color': shade(color, -0.45, -0.1), 'fill-opacity': fill / 100 } });
    map.addLayer({
      id: `${id}-line`, type: 'line', source: id, paint: { 'line-color': color, 'line-width': 1.6, 'line-dasharray': [2, 1.5] },
    });
    return () => {
      [`${id}-line`, `${id}-fill`].forEach((l) => map.getLayer(l) && map.removeLayer(l));
      if (map.getSource(id)) map.removeSource(id);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [map, isLoaded, id, color, fill]);
  useEffect(() => {
    const source: any = map?.getSource(id);
    source?.setData?.(data);
  }, [map, id, data]);
  return null;
}

/** The latitude and longitude under the pointer. */
function Coordinates({ inset = 0 }: { inset?: number }) {
  const { map, isLoaded } = useMap();
  const [at, setAt] = useState<{ lat: number; lng: number } | null>(null);
  useEffect(() => {
    if (!map || !isLoaded) return undefined;
    const move = (e: any) => setAt({ lat: e.lngLat.lat, lng: e.lngLat.lng });
    map.on('mousemove', move);
    return () => { map.off('mousemove', move); };
  }, [map, isLoaded]);
  if (!at) return null;
  const deg = (v: number, pos: string, neg: string) => `${Math.abs(v).toFixed(3)}° ${v < 0 ? neg : pos}`;
  return (
    <div className="tw:pointer-events-none tw:absolute tw:bottom-2 tw:z-10 tw:rounded-md tw:bg-neutral-900/80 tw:px-2.5 tw:py-1 tw:text-[11px] tw:font-medium tw:tabular-nums tw:text-white" style={{ left: `calc(${inset}% + 0.5rem)` }} data-testid="map-coords">
      {deg(at.lat, 'N', 'S')}&nbsp;&nbsp;{deg(at.lng, 'E', 'W')}
    </div>
  );
}

/** A Map / Satellite switch over the map's top left corner. */
function QuickSwitch({ basemap, onBasemap, inset = 0 }: { basemap: Basemap; onBasemap: (b: Basemap) => void; inset?: number }) {
  const satellite = basemap === 'satellite';
  const button = (on: boolean, label: string, target: Basemap) => (
    <button
      type="button"
      aria-pressed={on}
      onClick={() => onBasemap(target)}
      className={`tw:cursor-pointer tw:rounded-md tw:border-0 tw:px-3 tw:py-1 tw:text-xs tw:font-semibold ${on ? 'tw:bg-white tw:text-neutral-900 tw:shadow-sm' : 'tw:bg-transparent tw:text-neutral-600 tw:hover:text-neutral-900'}`}
    >
      {label}
    </button>
  );
  return (
    <div className="tw:absolute tw:top-2 tw:z-10 tw:flex tw:gap-0.5 tw:rounded-lg tw:bg-neutral-100/95 tw:p-1 tw:shadow" style={{ left: `calc(${inset}% + 0.5rem)` }} role="group" aria-label="Basemap" data-testid="map-quick-switch">
      {button(!satellite, 'Map', 'voyager')}
      {button(satellite, 'Satellite', 'satellite')}
    </div>
  );
}

export type MapVisualProps = {
  chart: ChartSpec; rows: Row[]; look: Lookup; load?: (query: Record<string, any>) => Promise<Row[]>;
  // Takes the basemap and layers chosen on the map into the chart; absent where it cannot change.
  onFormat?: (patch: Partial<ChartSpec['format']>) => void;
};

export default function MapVisual({
  chart, rows, look, load, onFormat,
}: MapVisualProps) {
  const basePath = (usePlaygroundContext()?.basePath || '').replace(/\/$/, '');
  const { format } = chart;
  const surface = useThemeColor('--pg-surface');
  // Areas without data: the card's color, a step darker (light theme) or lighter (dark).
  const dark = typeof document !== 'undefined' && document.documentElement.dataset.theme === 'dark';
  const empty = shade(surface, dark ? 0.1 : -0.08, 0);
  const palette = readablePalette(DASHBOARD_PALETTES[format.palette] ?? DASHBOARD_PALETTES.bossa, surface);
  const [tip, setTip] = useState<Tip>(null);
  const showTip = format.tooltip !== 'none' ? setTip : () => undefined;
  const box = useRef<HTMLDivElement>(null);
  // The basemap: the chart's, until whoever looks picks another on the map.
  const [basemap, setBasemap] = useState<Basemap>(format.basemap);
  useEffect(() => setBasemap(format.basemap), [format.basemap]);
  const transformRequest = useMemo(() => withLogin(basePath), [basePath]);
  const mapStyle = useMemo(() => ({ ...basemapStyle(basemap), transformRequest }), [basemap, transformRequest]);
  // The layers on, at their opacity: the chart's, until whoever looks changes them.
  const savedOverlays = JSON.stringify(format.mapOverlays);
  const [rasterOn, setRasterOn] = useState<Record<string, number>>(format.mapOverlays);
  useEffect(() => setRasterOn(format.mapOverlays), [savedOverlays]); // eslint-disable-line react-hooks/exhaustive-deps
  // A change on the map: this view's, and the chart's where it can change (the dashboard then has
  // something to save, and opens with it next time).
  const choose = (nextBasemap: Basemap, nextOverlays: Record<string, number>) => {
    setBasemap(nextBasemap);
    setRasterOn(nextOverlays);
    onFormat?.({ basemap: nextBasemap, mapOverlays: nextOverlays });
  };
  // The last opacity of a layer turned off, for when it comes back.
  const lastOpacity = useRef<Record<string, number>>({});
  // A layer of the model needs the map's queries.
  const offered = MAP_OVERLAYS.filter((o) => !o.cube || load);
  const rasters: Rasters = {
    on: offered.filter((o) => o.key in rasterOn).map((o) => ({ overlay: o, opacity: rasterOn[o.key] })),
    entries: offered.map((o) => ({
      key: o.key, label: o.label, group: o.group, visible: o.key in rasterOn, opacity: rasterOn[o.key] ?? o.opacity,
    })),
    toggle: (key, visible) => {
      const next = { ...rasterOn };
      if (visible) {
        next[key] = lastOpacity.current[key] ?? MAP_OVERLAYS.find((o) => o.key === key)!.opacity;
      } else {
        lastOpacity.current[key] = next[key];
        delete next[key];
      }
      choose(basemap, next);
    },
    opacity: (key, value) => {
      if (key in rasterOn) choose(basemap, { ...rasterOn, [key]: value });
    },
    basePath,
    load,
    palette,
    stroke: surface,
    onTip: showTip,
  };
  const switcher = format.mapLayerSwitch
    ? { basemap, onBasemap: (b: Basemap) => choose(b, rasterOn) }
    : null;

  if (chart.visual === 'filledMap') {
    return <FilledMap chart={chart} rows={rows} look={look} base={palette[0]} empty={empty} stroke={surface} mapStyle={mapStyle} switcher={switcher} rasters={rasters} tip={tip} onTip={showTip} box={box} />;
  }

  return <PointMap chart={chart} rows={rows} look={look} palette={palette} surface={surface} mapStyle={mapStyle} switcher={switcher} rasters={rasters} tip={tip} onTip={showTip} box={box} load={load} />;
}

type Switcher = { basemap: Basemap; onBasemap: (b: Basemap) => void } | null;
type Rasters = {
  on: { overlay: MapOverlay; opacity: number }[];
  entries: Overlay[];
  toggle: (key: string, visible: boolean) => void;
  opacity: (key: string, value: number) => void;
  basePath: string;
  load?: MapVisualProps['load'];
  palette: readonly string[];
  stroke: string;
  onTip: (t: Tip) => void;
};

/** The layers laid over the basemap, in the catalog's order (later ones above). */
function Rasters({ rasters }: { rasters: Rasters }) {
  return (
    <>
      {rasters.on.map(({ overlay, opacity }) => (overlay.cube
        ? (rasters.load ? <ModelOverlay key={overlay.key} overlay={overlay} opacity={opacity} load={rasters.load} palette={rasters.palette} stroke={rasters.stroke} onTip={rasters.onTip} /> : null)
        : <RasterOverlay key={overlay.key} overlay={overlay} opacity={opacity} basePath={rasters.basePath} />))}
    </>
  );
}

/** The layers button, over the map's top right corner, under its zoom buttons: the map's data
 * layers, then what can lie over the basemap. */
function LayersButton({
  switcher, rasters, overlays = [], onOverlay = () => undefined,
}: {
  switcher: Switcher; rasters: Rasters; overlays?: Overlay[]; onOverlay?: (key: string, visible: boolean) => void;
}) {
  if (!switcher) return null;
  const isRaster = (key: string) => rasters.entries.some((e) => e.key === key);
  return (
    <div className="tw:absolute tw:right-2.5 tw:top-[92px] tw:z-10">
      <MapLayerSwitcher
        basemap={switcher.basemap}
        onBasemap={switcher.onBasemap}
        overlays={[...overlays, ...rasters.entries]}
        onOverlay={(key, visible) => (isRaster(key) ? rasters.toggle(key, visible) : onOverlay(key, visible))}
        onOpacity={rasters.opacity}
      />
    </div>
  );
}

function PointMap({
  chart, rows, look, palette, surface, mapStyle, switcher, rasters, tip, onTip, box, load,
}: MapVisualProps & {
  palette: readonly string[]; surface: string; mapStyle: BasemapProps & { transformRequest?: RequestTransformFunction }; switcher: Switcher; rasters: Rasters; tip: Tip; onTip: (t: Tip) => void; box: RefObject<HTMLDivElement>;
}) {
  const { format } = chart;
  // The data layers hidden from the layers button.
  const [hidden, setHidden] = useState<Set<string>>(() => new Set());
  const shows = (key: string) => !hidden.has(key);
  const [popup, setPopup] = useState<Popup>(null);
  const [hovered, setHovered] = useState<string | null>(null);
  const { features, groups } = useMemo(() => pointFeatures(rows, chart, look, palette, format.bubbleMax), [rows, chart, look, palette, format.bubbleMax]);
  const lines = useMemo(() => (format.mapDraw === 'points' ? [] : routeLines(features)), [features, format.mapDraw]);
  // The route layer: its own query (e.g. the cables under the events), drawn under the points.
  const layerQuery = useMemo(() => pathQuery(chart, look.kind), [chart, look]);
  const layerKey = JSON.stringify(layerQuery);
  const [layerRows, setLayerRows] = useState<Row[]>([]);
  useEffect(() => {
    let live = true;
    if (!layerQuery || !load) {
      setLayerRows([]);
      return undefined;
    }
    load(layerQuery).then((r) => live && setLayerRows(r), () => live && setLayerRows([]));
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [layerKey, load]);
  // The secondary points: their own query, with the dashboard's filters (load).
  const subsQuery = useMemo(() => subQuery(chart, look.kind), [chart, look]);
  const subsKey = JSON.stringify(subsQuery);
  const [subRows, setSubRows] = useState<Row[]>([]);
  useEffect(() => {
    let live = true;
    if (!subsQuery || !load) {
      setSubRows([]);
      return undefined;
    }
    load(subsQuery).then((r) => live && setSubRows(r), () => live && setSubRows([]));
    return () => { live = false; };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [subsKey, load]);
  const subs = useMemo(() => subPoints(subRows, chart, look), [subRows, chart, look]);
  const mains = useMemo(() => features.features.map((f) => ({
    name: f.properties.name, longitude: f.geometry.coordinates[0] as number, latitude: f.geometry.coordinates[1] as number,
  })), [features]);
  const layerLines = useMemo(() => {
    if (!layerRows.length) return [];
    const w = chart.wells;
    const asPoints = {
      ...chart, wells: { latitude: w.pathLatitude, longitude: w.pathLongitude, route: w.pathRoute, order: w.pathOrder },
    } as ChartSpec;
    return routeLines(pointFeatures(layerRows, asPoints, look, [DASHBOARD_COLORS.sky], 1).features);
  }, [layerRows, chart, look]);
  // Marked points (e.g. faults) are markers; the rest are circles, unless only routes are drawn.
  const marked = useMemo(() => features.features.filter((f) => f.properties.mark), [features]);
  const markedData = useMemo(() => ({ ...features, features: marked }), [features, marked]);
  const plain = useMemo(
    () => ({ ...features, features: features.features.filter((f) => !f.properties.mark) }),
    [features],
  );
  const drawsPoints = format.mapDraw !== 'routes' || !lines.length;
  const withIcons = Boolean(chart.wells.icon?.length);
  const kinds = useMemo(() => iconLegend(features), [features]);
  const showPoints = drawsPoints && shows('points');
  const overlays: Overlay[] = [
    ...(layerLines.length ? [{ key: 'layer', label: 'Route layer', visible: shows('layer') }] : []),
    ...(lines.length ? [{ key: 'routes', label: 'Routes', visible: shows('routes') }] : []),
    ...(drawsPoints && plain.features.length ? [{ key: 'points', label: format.clusters ? 'Clusters' : 'Points', visible: shows('points') }] : []),
    ...(marked.length ? [{ key: 'markers', label: 'Markers', visible: shows('markers') }] : []),
  ];
  const toggle = (key: string, visible: boolean) => setHidden((h) => {
    const next = new Set(h);
    if (visible) next.delete(key); else next.add(key);
    return next;
  });
  const open = (index: number) => {
    if (!format.mapPopup) return;
    const f = features.features[index];
    if (!f) return;
    const p = f.properties;
    const [longitude, latitude] = f.geometry.coordinates as [number, number];
    setPopup({
      longitude,
      latitude,
      title: p.mark || p.label || p.route || p.group || 'Point',
      fields: p.fields.length ? p.fields : [p.group, p.text].filter(Boolean).map((v, i) => ({ name: i ? 'Value' : 'Group', value: v })),
    });
  };
  return (
    <div ref={box} className="tw:relative tw:h-full tw:w-full tw:overflow-hidden tw:rounded-md" data-testid="map-points" data-routes={lines.length} data-layer-routes={layerLines.length} data-markers={marked.length}>
      <Map {...mapStyle} center={[0, 20]} zoom={1} scrollZoom={false} attributionControl={mapStyle.blank ? false : { compact: true }}>
        <MapControls position="top-right" />
        <CollapsedAttribution />
        <Frame bounds={frameWithSubs(boundsOf(features), subs, mains.length)} icons={withIcons} inset={format.mapInsetLeft} />
        {format.mapCoords ? <Coordinates inset={format.mapInsetLeft} /> : null}
        <Rasters rasters={rasters} />
        {shows('layer') && format.pathStyle === 'outline' ? <Outlines lines={layerLines} color="#5eead4" fill={format.outlineFill} /> : null}
        {(shows('layer') && format.pathStyle !== 'outline' ? layerLines : []).map((l) => (
          <MapRoute
            key={`layer-${l.name}`}
            id={`layer-route-${l.name}`}
            coordinates={l.coordinates}
            color={l.color}
            width={Math.max(1, format.routeWidth - 1)}
            opacity={hovered && hovered !== l.name ? 0.35 : 0.75}
            active={hovered === l.name}
            activeWidth={format.routeWidth + 1}
            onMouseEnter={() => setHovered(l.name)}
            onMouseLeave={() => setHovered((h) => (h === l.name ? null : h))}
            onClick={() => {
              if (!format.mapPopup) return;
              const [longitude, latitude] = l.coordinates[Math.floor(l.coordinates.length / 2)];
              setPopup({
                longitude,
                latitude,
                title: l.name,
                fields: [
                  { name: 'Length', value: `${l.km.toLocaleString('en-US', { maximumFractionDigits: 1 })} km` },
                  { name: 'Points', value: String(l.coordinates.length) },
                ],
              });
            }}
          />
        ))}
        {(shows('routes') ? lines : []).map((l) => (
          <MapRoute
            key={l.name}
            id={`route-${l.name}`}
            coordinates={l.coordinates}
            color={l.color}
            width={format.routeWidth}
            opacity={hovered && hovered !== l.name ? 0.45 : 0.9}
            active={hovered === l.name}
            activeWidth={format.routeWidth + 2}
            onMouseEnter={() => setHovered(l.name)}
            onMouseLeave={() => setHovered((h) => (h === l.name ? null : h))}
            onClick={() => {
              if (!format.mapPopup) return;
              const [longitude, latitude] = l.coordinates[Math.floor(l.coordinates.length / 2)];
              const legend = chart.wells.legend?.[0];
              setPopup({
                longitude,
                latitude,
                title: l.name,
                fields: [
                  ...(legend && l.group ? [{ name: look.title(legend), value: l.group }] : []),
                  { name: 'Length', value: `${l.km.toLocaleString('en-US', { maximumFractionDigits: 1 })} km` },
                  { name: 'Points', value: String(l.coordinates.length) },
                ],
              });
            }}
          />
        ))}
        {showPoints ? <SubMarks subs={subs} mains={mains} minZoom={format.subZoom} /> : null}
        {showPoints && withIcons ? <IconMarks data={plain} clusterZoom={format.clusterZoom} onPick={open} /> : null}
        {showPoints && !withIcons ? (format.clusters ? (
          <MapClusterLayer
            data={plain as any}
            pointColor={palette[0]}
            clusterColors={[shade(palette[0], 0.2, 0), palette[0], shade(palette[0], -0.15, 0)]}
          />
        ) : (
          <Circles data={plain} onTip={onTip} onPick={open} stroke={surface} />
        )) : null}
        {marked.length && shows('markers') ? (
          <Markers
            data={markedData}
            onTip={onTip}
            onPick={open}
            stroke={surface}
            color={DASHBOARD_COLORS.red}
            blink={format.mapBlink}
          />
        ) : null}
        {popup ? (
          <MapPopup longitude={popup.longitude} latitude={popup.latitude} onClose={() => setPopup(null)} closeButton>
            <PopupBody popup={popup} />
          </MapPopup>
        ) : null}
      </Map>
      <LayersButton switcher={switcher} rasters={rasters} overlays={overlays} onOverlay={toggle} />
      {format.mapQuickSwitch && switcher ? <QuickSwitch basemap={switcher.basemap} onBasemap={switcher.onBasemap} inset={format.mapInsetLeft} /> : null}
      {kinds.length && format.legend !== 'none' ? (
        <div className="tw:absolute tw:bottom-6 tw:right-2 tw:z-10 tw:flex tw:flex-wrap tw:items-center tw:gap-x-3 tw:gap-y-1 tw:rounded-lg tw:bg-white/95 tw:px-3 tw:py-1.5 tw:text-xs tw:font-medium tw:text-neutral-900 tw:shadow" data-testid="map-icon-legend">
          {kinds.map((k) => (
            <span key={k.name} className="tw:flex tw:items-center tw:gap-1">
              <AssetIconView kind={k.icon} size={26} />
              {k.name}
            </span>
          ))}
        </div>
      ) : null}
      {hovered ? (
        <div className="tw:pointer-events-none tw:absolute tw:left-2 tw:top-2 tw:rounded-md tw:border tw:border-border tw:bg-popover/90 tw:px-2 tw:py-1 tw:text-xs tw:text-popover-foreground">{hovered}</div>
      ) : null}
      {groups.length && !withIcons && format.legend !== 'none' ? (
        <div className="tw:absolute tw:bottom-2 tw:left-2 tw:flex tw:max-w-[70%] tw:flex-wrap tw:gap-x-3 tw:gap-y-1 tw:rounded-md tw:border tw:border-border tw:bg-popover/90 tw:px-2 tw:py-1 tw:text-xs tw:text-popover-foreground" data-testid="map-legend">
          {groups.map((g) => (
            <span key={g.name} className="tw:flex tw:items-center tw:gap-1">
              <span className="tw:size-2.5 tw:rounded-full" style={{ background: g.color }} />
              {g.name}
            </span>
          ))}
        </div>
      ) : null}
      {features.features.length ? null : (
        <div className="tw:absolute tw:inset-x-0 tw:top-2 tw:text-center tw:text-xs tw:text-muted-foreground">No rows with a valid latitude and longitude</div>
      )}
      <Tooltip tip={tip} />
    </div>
  );
}

function FilledMap({
  chart, rows, look, base, empty, stroke, mapStyle, switcher, rasters, tip, onTip, box,
}: MapVisualProps & {
  base: string; empty: string; stroke: string; mapStyle: BasemapProps & { transformRequest?: RequestTransformFunction }; switcher: Switcher; rasters: Rasters; tip: Tip; onTip: (t: Tip) => void; box: RefObject<HTMLDivElement>;
}) {
  const [areasShown, setAreasShown] = useState(true);
  const [geo, setGeo] = useState<Boundaries | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let live = true;
    loadBoundaries().then((b) => live && setGeo(b), () => live && setFailed(true));
    return () => { live = false; };
  }, []);
  const filled = useMemo(
    () => (geo ? filledFeatures(rows, chart, look, geo, chart.format.mapRegion, base, empty) : null),
    [geo, rows, chart, look, base, empty],
  );
  if (failed) return <div className="tw:flex tw:h-full tw:items-center tw:justify-center tw:text-xs">Could not load the boundaries</div>;
  const view = filled?.scope === 'brazil' ? VIEWS.brazil : VIEWS.world;
  return (
    <div ref={box} className="tw:relative tw:h-full tw:w-full tw:overflow-hidden tw:rounded-md" data-testid="map-filled" data-scope={filled?.scope}>
      <Map {...mapStyle} center={VIEWS.world.center} zoom={VIEWS.world.zoom} scrollZoom={false} loading={!filled} attributionControl={mapStyle.blank ? false : { compact: true }}>
        <MapControls position="top-right" />
        <CollapsedAttribution />
        {filled ? (
          <>
            <Frame bounds={'bounds' in view ? view.bounds : [[-150, -55], [170, 75]]} />
            <Rasters rasters={rasters} />
            {areasShown ? (
            <MapGeoJSON
              data={filled.features as any}
              fillPaint={{ 'fill-color': ['get', 'fill'], 'fill-opacity': 0.88 }}
              linePaint={{ 'line-color': stroke, 'line-width': 0.6 }}
              interactive
              onHover={(e) => {
                const p: any = e?.feature.properties;
                onTip(e && p ? {
                  x: e.originalEvent.point.x, y: e.originalEvent.point.y, title: p.name, text: p.value === null ? 'No data' : `${p.label === p.name ? '' : `${p.label}: `}${p.text}`,
                } : null);
              }}
            />
            ) : null}
          </>
        ) : null}
      </Map>
      <LayersButton
        switcher={switcher}
        rasters={rasters}
        overlays={filled ? [{ key: 'areas', label: 'Areas', visible: areasShown }] : []}
        onOverlay={(_, visible) => setAreasShown(visible)}
      />
      {filled?.unmatched.length ? (
        <div className="tw:absolute tw:bottom-2 tw:left-2 tw:max-w-[70%] tw:truncate tw:rounded-md tw:border tw:border-border tw:bg-popover/90 tw:px-2 tw:py-1 tw:text-xs tw:text-muted-foreground" title={filled.unmatched.join(', ')} data-testid="map-unmatched">
          {`Not on the map: ${filled.unmatched.slice(0, 5).join(', ')}${filled.unmatched.length > 5 ? ` and ${filled.unmatched.length - 5} more` : ''}`}
        </div>
      ) : null}
      <Tooltip tip={tip} />
    </div>
  );
}
