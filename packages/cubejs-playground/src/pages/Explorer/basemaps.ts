// The basemaps a dashboard map can show under its data: CARTO's vector styles,
// Esri's imagery, OpenTopoMap's relief, or none (no internet needed). Each one
// names its source, as their terms require while their tiles show.

import type { StyleSpecification } from 'maplibre-gl';

import type { BASEMAPS } from './dashboards';

export type Basemap = (typeof BASEMAPS)[number];

export const BASEMAP_OPTIONS: { key: Basemap; label: string }[] = [
  { key: 'map', label: 'Streets' },
  { key: 'light', label: 'Light' },
  { key: 'lightNoLabels', label: 'Light, no labels' },
  { key: 'dark', label: 'Dark' },
  { key: 'darkNoLabels', label: 'Dark, no labels' },
  { key: 'voyager', label: 'Voyager' },
  { key: 'voyagerNoLabels', label: 'Voyager, no labels' },
  { key: 'canvas', label: 'Gray canvas' },
  { key: 'ocean', label: 'Ocean' },
  { key: 'satellite', label: 'Satellite' },
  { key: 'topo', label: 'Topographic' },
  { key: 'none', label: 'None (offline)' },
];

const CARTO = (name: string) => `https://basemaps.cartocdn.com/gl/${name}-gl-style/style.json`;

// Raster tiles under the data; the glyphs are for the cluster counts.
function raster(tiles: string[], attribution: string, maxzoom: number): StyleSpecification {
  return {
    version: 8,
    glyphs: 'https://demotiles.maplibre.org/font/{fontstack}/{range}.pbf',
    sources: {
      basemap: {
        type: 'raster', tiles, tileSize: 256, attribution, maxzoom,
      },
    },
    layers: [{ id: 'basemap', type: 'raster', source: 'basemap' }],
  };
}

const esri = (service: string) => [`https://server.arcgisonline.com/ArcGIS/rest/services/${service}/MapServer/tile/{z}/{y}/{x}`];

const CANVAS = raster(esri('Canvas/World_Light_Gray_Base'), 'Tiles &copy; Esri &mdash; Esri, HERE, Garmin, &copy; OpenStreetMap contributors', 16);

const OCEAN_CREDIT = 'Tiles &copy; Esri &mdash; Sources: GEBCO, NOAA, CHS, OSU, UNH, CSUMB, National Geographic, DeLorme, NAVTEQ, and Esri';
const OCEAN = raster(esri('Ocean/World_Ocean_Base'), OCEAN_CREDIT, 13);

const SATELLITE_TILES = esri('World_Imagery');
const SATELLITE_CREDIT = 'Tiles &copy; Esri &mdash; Source: Esri, Maxar, Earthstar Geographics, and the GIS User Community';
const SATELLITE = raster(SATELLITE_TILES, SATELLITE_CREDIT, 19);

const TOPO_TILES = ['a', 'b', 'c'].map((s) => `https://${s}.tile.opentopomap.org/{z}/{x}/{y}.png`);
const TOPO_CREDIT = 'Map data &copy; <a href="https://www.openstreetmap.org/copyright">OpenStreetMap</a> contributors, SRTM | Style &copy; <a href="https://opentopomap.org">OpenTopoMap</a> (CC-BY-SA)';
const TOPO = raster(TOPO_TILES, TOPO_CREDIT, 17);

export type BasemapProps = {
  blank?: boolean;
  styles?: { light: string | StyleSpecification; dark: string | StyleSpecification };
};

// The `Map` props of a basemap: Streets follows the theme (the map's own
// default), the others look the same in both.
export function basemapStyle(basemap: Basemap): BasemapProps {
  const same = (style: string | StyleSpecification) => ({ styles: { light: style, dark: style } });
  switch (basemap) {
    case 'none': return { blank: true };
    case 'light': return same(CARTO('positron'));
    case 'lightNoLabels': return same(CARTO('positron-nolabels'));
    case 'dark': return same(CARTO('dark-matter'));
    case 'darkNoLabels': return same(CARTO('dark-matter-nolabels'));
    case 'voyager': return same(CARTO('voyager'));
    case 'voyagerNoLabels': return same(CARTO('voyager-nolabels'));
    case 'canvas': return same(CANVAS);
    case 'ocean': return same(OCEAN);
    case 'satellite': return same(SATELLITE);
    case 'topo': return same(TOPO);
    default: return {};
  }
}

// What a map can lay over its basemap, under its data, each at its opacity
// (several at once blend): reference marks, other basemaps to blend in, and
// Brazil's public data on energy, mining, protected land and transport.
// ANEEL's server lets no browser read it (no CORS): its layers come through
// this server (`proxy`), which asks only for these.
export type MapOverlay = {
  key: string;
  label: string;
  group: 'Reference' | 'Blend' | 'Energy' | 'Mining and land' | 'Transport';
  tiles?: string[];
  proxy?: string;
  // Drawn from this cube of the model (points), not from tiles.
  cube?: string;
  attribution: string;
  // How see-through it starts.
  opacity: number;
  minzoom?: number;
  maxzoom: number;
};

// A box of an ArcGIS MapServer as a 256px image: MapLibre fills in the box.
const arcgisExport = (service: string, layers: string) => [
  `${service}/MapServer/export?bbox={bbox-epsg-3857}&bboxSR=3857&imageSR=3857&size=256,256&format=png32&transparent=true&f=image&layers=${layers}`,
];
const ANM = (service: string, layers: string) => arcgisExport(`https://geo.anm.gov.br/arcgis/rest/services/SIGMINE/${service}`, layers);
const ANEEL_CREDIT = 'Power sector data &copy; <a href="https://sigel.aneel.gov.br">ANEEL SIGEL</a>';
const ANM_CREDIT = 'Mining and land data &copy; <a href="https://geo.anm.gov.br">ANM SIGMINE</a>';

export const MAP_OVERLAYS: MapOverlay[] = [
  {
    key: 'labels', label: 'Labels and borders', group: 'Reference', tiles: esri('Reference/World_Boundaries_and_Places'), attribution: 'Labels &copy; Esri &mdash; Esri, HERE, Garmin', opacity: 1, maxzoom: 19,
  },
  {
    key: 'seamarks', label: 'Nautical marks', group: 'Reference', tiles: ['https://tiles.openseamap.org/seamark/{z}/{x}/{y}.png'], attribution: 'Nautical marks &copy; <a href="https://www.openseamap.org">OpenSeaMap</a> contributors', opacity: 1, maxzoom: 18,
  },
  {
    key: 'satellite', label: 'Satellite', group: 'Blend', tiles: SATELLITE_TILES, attribution: SATELLITE_CREDIT, opacity: 0.5, maxzoom: 19,
  },
  {
    key: 'topo', label: 'Topographic', group: 'Blend', tiles: TOPO_TILES, attribution: TOPO_CREDIT, opacity: 0.5, maxzoom: 17,
  },
  {
    key: 'relief', label: 'Shaded relief', group: 'Blend', tiles: esri('World_Shaded_Relief'), attribution: 'Tiles &copy; Esri &mdash; Source: Esri', opacity: 0.5, maxzoom: 13,
  },
  {
    key: 'ocean', label: 'Ocean floor', group: 'Blend', tiles: esri('Ocean/World_Ocean_Base'), attribution: OCEAN_CREDIT, opacity: 0.5, maxzoom: 13,
  },
  {
    key: 'wind', label: 'Wind farms and turbines', group: 'Energy', proxy: 'wind', attribution: ANEEL_CREDIT, opacity: 1, maxzoom: 19,
  },
  {
    key: 'solar', label: 'Solar plants', group: 'Energy', proxy: 'solar', attribution: ANEEL_CREDIT, opacity: 1, maxzoom: 19,
  },
  {
    key: 'power-plants', label: 'Power plants (all sources)', group: 'Energy', proxy: 'power-plants', attribution: ANEEL_CREDIT, opacity: 1, maxzoom: 19,
  },
  {
    key: 'transmission', label: 'Transmission lines and substations', group: 'Energy', proxy: 'transmission', attribution: ANEEL_CREDIT, opacity: 1, maxzoom: 19,
  },
  {
    key: 'oil-gas', label: 'Oil and gas fields (GEM)', group: 'Energy', cube: 'gem_oil_gas_fields', attribution: 'Oil and gas fields &copy; <a href="https://globalenergymonitor.org">Global Energy Monitor</a> (CC BY 4.0)', opacity: 0.85, maxzoom: 19,
  },
  {
    key: 'mining', label: 'Mining rights and artisanal mining reserves', group: 'Mining and land', tiles: ANM('dados_anm', 'show:0,4'), attribution: ANM_CREDIT, opacity: 0.8, minzoom: 5, maxzoom: 19,
  },
  {
    key: 'conservation', label: 'Conservation units', group: 'Mining and land', tiles: ANM('protecao_conservacao_natureza', 'show:0'), attribution: ANM_CREDIT, opacity: 0.7, minzoom: 5, maxzoom: 19,
  },
  {
    key: 'indigenous', label: 'Indigenous lands and maroon communities', group: 'Mining and land', tiles: ANM('sociedade_cultura', 'show:2,3'), attribution: ANM_CREDIT, opacity: 0.7, minzoom: 5, maxzoom: 19,
  },
  {
    key: 'geology', label: 'Geology', group: 'Mining and land', tiles: ANM('geociencias', 'show:2'), attribution: ANM_CREDIT, opacity: 0.6, minzoom: 5, maxzoom: 19,
  },
  {
    key: 'transport', label: 'Ports, roads and railways', group: 'Transport', tiles: ANM('transportes', 'show:0,1,2'), attribution: ANM_CREDIT, opacity: 1, maxzoom: 19,
  },
];

// The tiles of a layer: its own server's, or this server's for a proxied one.
export function overlayTiles(overlay: MapOverlay, basePath: string): string[] {
  if (overlay.proxy) {
    return [`${basePath.replace(/\/$/, '')}/v1/map-layers/${overlay.proxy}?bbox={bbox-epsg-3857}`];
  }
  return overlay.tiles ?? [];
}

// The layers a chart keeps on (key: opacity): known ones only, the opacity
// held between 0 and 1.
export function parseOverlays(raw: unknown): Record<string, number> {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return {};
  const out: Record<string, number> = {};
  Object.entries(raw as Record<string, unknown>).forEach(([key, v]) => {
    if (typeof v !== 'number' || !Number.isFinite(v)) return;
    if (!MAP_OVERLAYS.some((o) => o.key === key)) return;
    out[key] = Math.min(1, Math.max(0, v));
  });
  return out;
}
