// The map visuals, on mapcn's MapLibre map: a filled map (countries or Brazil's states colored by
// a measure) and a point map (a circle per row). Loaded on demand, with the boundaries, only when a
// dashboard has a map.

import {
  RefObject, useEffect, useId, useMemo, useRef, useState,
} from 'react';
import type { FeatureCollection, Point } from 'geojson';

import {
  Map, MapClusterLayer, MapControls, MapGeoJSON, MapPopup, MapRoute, useMap,
} from '@/components/ui/map';

import {
  DASHBOARD_COLORS, DASHBOARD_PALETTES, readablePalette, shade,
} from '../../QueryBuilderV2/utils/chart-colors';
import { useThemeColor } from '../../shared/useThemeColor';
import { Row } from '../Schema/preview';
import { ChartSpec, pathQuery } from './dashboards';
import {
  boundsOf, Boundaries, filledFeatures, PointProps, pointFeatures, PopupField, routeLines,
} from './maps';
import type { Lookup } from './shape';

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

/** Frames the map on a box once it is loaded, and again when the box changes. */
function Frame({ bounds }: { bounds: [[number, number], [number, number]] | null }) {
  const { map, isLoaded } = useMap();
  const key = JSON.stringify(bounds);
  useEffect(() => {
    if (!map || !isLoaded || !bounds) return;
    const [[w, s], [e, n]] = bounds;
    // A single point gets a box around it.
    const pad = w === e && s === n ? 0.5 : 0;
    // Room for what sits over the map: the legend and attribution below, the zoom buttons right.
    map.fitBounds([[w - pad, s - pad], [e + pad, n + pad]], {
      padding: { top: 24, left: 24, right: 56, bottom: 64 }, maxZoom: 12, duration: 0,
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [map, isLoaded, key]);
  return null;
}

/** Circles sized and colored per point (MapLibre data-driven paint), with a hover tooltip. */
function Circles({
  data, onTip, onPick, stroke,
}: { data: FeatureCollection<Point, PointProps>; onTip: (t: Tip) => void; onPick: (index: number) => void; stroke: string }) {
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
        'circle-opacity': 0.8,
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

export type MapVisualProps = { chart: ChartSpec; rows: Row[]; look: Lookup; load?: (query: Record<string, any>) => Promise<Row[]> };

export default function MapVisual({
  chart, rows, look, load,
}: MapVisualProps) {
  const { format } = chart;
  const surface = useThemeColor('--pg-surface');
  // Areas without data: the card's color, a step darker (light theme) or lighter (dark).
  const dark = typeof document !== 'undefined' && document.documentElement.dataset.theme === 'dark';
  const empty = shade(surface, dark ? 0.1 : -0.08, 0);
  const palette = readablePalette(DASHBOARD_PALETTES[format.palette] ?? DASHBOARD_PALETTES.bossa, surface);
  const [tip, setTip] = useState<Tip>(null);
  const showTip = format.tooltip !== 'none' ? setTip : () => undefined;
  const box = useRef<HTMLDivElement>(null);
  const mapStyle = format.basemap === 'none' ? { blank: true } : {};

  if (chart.visual === 'filledMap') {
    return <FilledMap chart={chart} rows={rows} look={look} base={palette[0]} empty={empty} stroke={surface} mapStyle={mapStyle} tip={tip} onTip={showTip} box={box} />;
  }

  return <PointMap chart={chart} rows={rows} look={look} palette={palette} surface={surface} mapStyle={mapStyle} tip={tip} onTip={showTip} box={box} load={load} />;
}

function PointMap({
  chart, rows, look, palette, surface, mapStyle, tip, onTip, box, load,
}: MapVisualProps & {
  palette: readonly string[]; surface: string; mapStyle: { blank?: boolean }; tip: Tip; onTip: (t: Tip) => void; box: RefObject<HTMLDivElement>;
}) {
  const { format } = chart;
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
  const showPoints = format.mapDraw !== 'routes' || !lines.length;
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
        <Frame bounds={boundsOf(features)} />
        {layerLines.map((l) => (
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
        {lines.map((l) => (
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
        {showPoints ? (format.clusters ? (
          <MapClusterLayer
            data={plain as any}
            pointColor={palette[0]}
            clusterColors={[shade(palette[0], 0.2, 0), palette[0], shade(palette[0], -0.15, 0)]}
          />
        ) : (
          <Circles data={plain} onTip={onTip} onPick={open} stroke={surface} />
        )) : null}
        {marked.length ? (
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
      {hovered ? (
        <div className="tw:pointer-events-none tw:absolute tw:left-2 tw:top-2 tw:rounded-md tw:border tw:border-border tw:bg-popover/90 tw:px-2 tw:py-1 tw:text-xs tw:text-popover-foreground">{hovered}</div>
      ) : null}
      {groups.length && format.legend !== 'none' ? (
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
  chart, rows, look, base, empty, stroke, mapStyle, tip, onTip, box,
}: MapVisualProps & {
  base: string; empty: string; stroke: string; mapStyle: { blank?: boolean }; tip: Tip; onTip: (t: Tip) => void; box: RefObject<HTMLDivElement>;
}) {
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
          </>
        ) : null}
      </Map>
      {filled?.unmatched.length ? (
        <div className="tw:absolute tw:bottom-2 tw:left-2 tw:max-w-[70%] tw:truncate tw:rounded-md tw:border tw:border-border tw:bg-popover/90 tw:px-2 tw:py-1 tw:text-xs tw:text-muted-foreground" title={filled.unmatched.join(', ')} data-testid="map-unmatched">
          {`Not on the map: ${filled.unmatched.slice(0, 5).join(', ')}${filled.unmatched.length > 5 ? ` and ${filled.unmatched.length - 5} more` : ''}`}
        </div>
      ) : null}
      <Tooltip tip={tip} />
    </div>
  );
}
