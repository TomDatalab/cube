// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  BASEMAP_OPTIONS, basemapStyle, MAP_OVERLAYS, overlayTiles, parseOverlays,
} from '../pages/Explorer/basemaps';
import { defaultFormat, parseFormat } from '../pages/Explorer/dashboards';
import { MapLayerSwitcher } from '../pages/Explorer/MapLayerSwitcher';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

describe('basemaps', () => {
  it('offers the streets, CARTO\'s with and without labels, Esri\'s, topographic and no basemap', () => {
    expect(BASEMAP_OPTIONS.map((b) => b.key)).toEqual([
      'map', 'light', 'lightNoLabels', 'dark', 'darkNoLabels', 'voyager', 'voyagerNoLabels',
      'canvas', 'ocean', 'satellite', 'topo', 'none',
    ]);
  });

  it('draws the CARTO basemaps without labels, Esri\'s gray canvas and ocean', () => {
    expect(String(basemapStyle('lightNoLabels').styles!.light)).toContain('positron-nolabels');
    expect(String(basemapStyle('darkNoLabels').styles!.light)).toContain('dark-matter-nolabels');
    expect(String(basemapStyle('voyagerNoLabels').styles!.light)).toContain('voyager-nolabels');
    const gray: any = basemapStyle('canvas').styles!.light;
    expect(gray.sources.basemap.tiles[0]).toContain('World_Light_Gray_Base');
    const ocean: any = basemapStyle('ocean').styles!.light;
    expect(ocean.sources.basemap.tiles[0]).toContain('World_Ocean_Base');
    expect(ocean.sources.basemap.attribution).toContain('Esri');
  });

  it('has reference, blend, energy, mining and land, and transport layers to lay over any basemap', () => {
    expect(MAP_OVERLAYS.map((o) => [o.group, o.key])).toEqual([
      ['Reference', 'labels'],
      ['Reference', 'seamarks'],
      ['Blend', 'satellite'],
      ['Blend', 'topo'],
      ['Blend', 'relief'],
      ['Blend', 'ocean'],
      ['Energy', 'wind'],
      ['Energy', 'solar'],
      ['Energy', 'power-plants'],
      ['Energy', 'transmission'],
      ['Energy', 'oil-gas'],
      ['Mining and land', 'mining'],
      ['Mining and land', 'conservation'],
      ['Mining and land', 'indigenous'],
      ['Mining and land', 'geology'],
      ['Transport', 'transport'],
    ]);
    MAP_OVERLAYS.forEach((o) => {
      expect(Boolean(o.tiles || o.proxy || o.cube), o.key).toBe(true);
      expect(o.label).toBeTruthy();
      expect(o.attribution).toBeTruthy();
      expect(o.opacity).toBeGreaterThan(0);
      expect(o.opacity).toBeLessThanOrEqual(1);
    });
    // Blending a basemap in: half see-through at first.
    expect(MAP_OVERLAYS.find((o) => o.key === 'satellite')!.opacity).toBe(0.5);
  });

  it('names every basemap, layer and group in English', () => {
    const names = [
      ...BASEMAP_OPTIONS.map((b) => b.label),
      ...MAP_OVERLAYS.flatMap((o) => [o.label, o.group, o.attribution]),
    ].join(' | ');
    expect(names).not.toMatch(/garimp|quilomb|terra|ind[ií]gena|unidade|usina|e[oó]lic|minera[çc][ãa]o|transmiss[ãa]o|[ãõçáéíóúâê]/i);
    expect(MAP_OVERLAYS.find((o) => o.key === 'mining')!.label).toBe('Mining rights and artisanal mining reserves');
    expect(MAP_OVERLAYS.find((o) => o.key === 'indigenous')!.label).toBe('Indigenous lands and maroon communities');
  });

  it('reads ANEEL\'s layers through the server, the others straight from theirs', () => {
    const at = (key: string) => overlayTiles(MAP_OVERLAYS.find((o) => o.key === key)!, '/cube')[0];
    expect(at('wind')).toBe('/cube/v1/map-layers/wind?bbox={bbox-epsg-3857}');
    expect(at('transmission')).toBe('/cube/v1/map-layers/transmission?bbox={bbox-epsg-3857}');
    expect(at('mining')).toBe('https://geo.anm.gov.br/arcgis/rest/services/SIGMINE/dados_anm/MapServer/export?bbox={bbox-epsg-3857}&bboxSR=3857&imageSR=3857&size=256,256&format=png32&transparent=true&f=image&layers=show:0,4');
    expect(at('labels')).toContain('World_Boundaries_and_Places');
    expect(at('seamarks')).toContain('openseamap');
    expect(MAP_OVERLAYS.find((o) => o.key === 'wind')!.attribution).toContain('ANEEL');
    expect(MAP_OVERLAYS.find((o) => o.key === 'mining')!.attribution).toContain('ANM');
  });

  it('keeps the known layers of a stored list, each with an opacity between 0 and 1', () => {
    expect(parseOverlays({ wind: 0.7, labels: 1, mars: 1, solar: 3, geology: -1, mining: 'x' })).toEqual({ wind: 0.7, labels: 1, solar: 1, geology: 0 });
    expect(parseOverlays(null)).toEqual({});
    expect(parseOverlays(['wind'])).toEqual({});
  });
});

describe('the map format', () => {
  it('keeps the new basemaps, the layers laid over them (none by default) and the layer switcher, which is on by default', () => {
    expect(defaultFormat().mapLayerSwitch).toBe(true);
    expect(defaultFormat().mapOverlays).toEqual({});
    expect(parseFormat({ basemap: 'ocean', mapOverlays: { wind: 0.6, nope: 1 } })).toMatchObject({ basemap: 'ocean', mapOverlays: { wind: 0.6 } });
    expect(parseFormat({ basemap: 'satellite', mapLayerSwitch: false })).toMatchObject({ basemap: 'satellite', mapLayerSwitch: false });
    expect(parseFormat({ basemap: 'mars' }).basemap).toBe('map');
  });
});

describe('the layer switcher on the map', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  const onBasemap = vi.fn();
  const onOverlay = vi.fn();
  const onOpacity = vi.fn();

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    onBasemap.mockReset();
    onOverlay.mockReset();
    onOpacity.mockReset();
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  async function open() {
    await act(async () => root.render(createElement(MapLayerSwitcher, {
      basemap: 'map',
      onBasemap,
      overlays: [
        { key: 'routes', label: 'Routes', visible: true },
        { key: 'points', label: 'Points', visible: false },
        { key: 'satellite', label: 'Satellite', visible: true, group: 'Blend', opacity: 0.5 },
        { key: 'wind', label: 'Wind farms', visible: false, group: 'Energy', opacity: 1 },
      ],
      onOverlay,
      onOpacity,
    })));
    await act(async () => (host.querySelector('[data-testid="map-layers"]') as HTMLButtonElement).click());
  }

  it('changes the basemap', async () => {
    await open();
    const radios = [...document.querySelectorAll('[data-testid^="map-basemap-"]')];
    expect(radios.map((r) => r.textContent)).toEqual(BASEMAP_OPTIONS.map((b) => b.label));
    expect(document.querySelector('[data-testid="map-basemap-map"]')?.getAttribute('aria-checked')).toBe('true');
    await act(async () => (document.querySelector('[data-testid="map-basemap-satellite"]') as HTMLElement).click());
    expect(onBasemap).toHaveBeenCalledWith('satellite');
  });

  it('shows and hides the data layers', async () => {
    await open();
    const routes = document.querySelector('[data-testid="map-overlay-routes"]') as HTMLElement;
    expect(routes.getAttribute('aria-checked')).toBe('true');
    expect(document.querySelector('[data-testid="map-overlay-points"]')?.getAttribute('aria-checked')).toBe('false');
    await act(async () => routes.click());
    expect(onOverlay).toHaveBeenCalledWith('routes', false);
  });

  it('lists the layers under their groups, with the opacity of those on', async () => {
    await open();
    const text = document.body.textContent!;
    expect(text).toContain('Blend');
    expect(text).toContain('Energy');
    const slider = document.querySelector('[data-testid="map-opacity-satellite"]') as HTMLInputElement;
    expect(slider.value).toBe('50');
    expect(document.querySelector('[data-testid="map-opacity-wind"]')).toBeNull();
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
      set.call(slider, '30');
      slider.dispatchEvent(new Event('input', { bubbles: true }));
      slider.dispatchEvent(new Event('change', { bubbles: true }));
    });
    expect(onOpacity).toHaveBeenCalledWith('satellite', 0.3);
  });

  it('has no separate save button: changes go to the chart as they are made', async () => {
    await open();
    expect(document.querySelector('[data-testid="map-layers-save"]')).toBeNull();
  });
});
