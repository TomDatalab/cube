// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

// MapLibre needs WebGL: the map records its props and draws its children.
const maps: any[] = [];
vi.mock('@/components/ui/map', () => {
  const { createElement: h } = require('react');
  return {
    Map: (props: any) => {
      maps.push(props);
      return h('div', { 'data-testid': 'map' }, props.children);
    },
    MapControls: () => null,
    MapClusterLayer: () => h('div', { 'data-testid': 'clusters' }),
    MapGeoJSON: () => h('div', { 'data-testid': 'areas' }),
    MapPopup: () => null,
    MapRoute: (p: any) => h('div', { 'data-testid': 'route', 'data-id': p.id }),
    useMap: () => ({ map: null, isLoaded: false }),
  };
});
vi.mock('../shared/useThemeColor', () => ({ useThemeColor: () => '#ffffff' }));

// eslint-disable-next-line import/first
import MapVisual from '../pages/Explorer/MapVisual';
// eslint-disable-next-line import/first
import { newChart } from '../pages/Explorer/dashboards';

const look = { kind: () => 'dimension' as const, title: (f: string) => f, type: () => 'string' };
const ROWS = [
  { 'C.lat': -22.9, 'C.lng': -43.2, 'C.route': 'A' },
  { 'C.lat': -23.0, 'C.lng': -43.1, 'C.route': 'A' },
];

function chart(format: Record<string, unknown> = {}) {
  const c = newChart('pointMap', {}, []);
  return {
    ...c,
    wells: { latitude: ['C.lat'], longitude: ['C.lng'], route: ['C.route'] },
    format: { ...c.format, mapDraw: 'both', ...format },
  } as any;
}

describe('the layers of a dashboard map', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    maps.length = 0;
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  async function render(c: any) {
    await act(async () => root.render(createElement(MapVisual, { chart: c, rows: ROWS, look })));
  }
  const button = () => host.querySelector('[data-testid="map-layers"]') as HTMLButtonElement | null;
  const lastMap = () => maps[maps.length - 1];

  it('has a layers button on the map, unless the settings turn it off', async () => {
    await render(chart());
    expect(button()).not.toBeNull();
    await render(chart({ mapLayerSwitch: false }));
    expect(button()).toBeNull();
  });

  it('starts on the chart\'s basemap and changes it from the button', async () => {
    await render(chart({ basemap: 'voyager' }));
    expect(String(lastMap().styles.light)).toContain('voyager');
    await act(async () => button()!.click());
    await act(async () => (document.querySelector('[data-testid="map-basemap-satellite"]') as HTMLElement).click());
    expect(lastMap().styles.light.sources.basemap.tiles[0]).toContain('World_Imagery');
    await act(async () => (document.querySelector('[data-testid="map-basemap-none"]') as HTMLElement).click());
    expect(lastMap().blank).toBe(true);
  });

  it('hides and shows the routes', async () => {
    await render(chart());
    expect(host.querySelectorAll('[data-testid="route"]').length).toBe(1);
    await act(async () => button()!.click());
    const routes = document.querySelector('[data-testid="map-overlay-routes"]') as HTMLElement;
    await act(async () => routes.click());
    expect(host.querySelectorAll('[data-testid="route"]').length).toBe(0);
    await act(async () => routes.click());
    expect(host.querySelectorAll('[data-testid="route"]').length).toBe(1);
  });

  it('lays the chart\'s layers over the basemap, at their opacity, and turns them on and off from the button', async () => {
    await render(chart({ mapOverlays: { seamarks: 1, satellite: 0.4 } }));
    expect(host.querySelector('[data-testid="map-overlay-layer-seamarks"]')).not.toBeNull();
    expect(host.querySelector('[data-testid="map-overlay-layer-satellite"]')?.getAttribute('data-opacity')).toBe('0.4');
    expect(host.querySelector('[data-testid="map-overlay-layer-labels"]')).toBeNull();
    await act(async () => button()!.click());
    await act(async () => (document.querySelector('[data-testid="map-overlay-labels"]') as HTMLElement).click());
    expect(host.querySelector('[data-testid="map-overlay-layer-labels"]')).not.toBeNull();
    await act(async () => (document.querySelector('[data-testid="map-overlay-seamarks"]') as HTMLElement).click());
    expect(host.querySelector('[data-testid="map-overlay-layer-seamarks"]')).toBeNull();
  });

  it('keeps each change made on the map in the chart, so the dashboard can be saved with it', async () => {
    const onFormat = vi.fn();
    await act(async () => root.render(createElement(MapVisual, { chart: chart({ basemap: 'map' }), rows: ROWS, look, onFormat })));
    await act(async () => button()!.click());
    await act(async () => (document.querySelector('[data-testid="map-basemap-ocean"]') as HTMLElement).click());
    expect(onFormat).toHaveBeenLastCalledWith({ basemap: 'ocean', mapOverlays: {} });
    await act(async () => (document.querySelector('[data-testid="map-overlay-wind"]') as HTMLElement).click());
    expect(onFormat).toHaveBeenLastCalledWith({ basemap: 'ocean', mapOverlays: { wind: 1 } });
    const slider = document.querySelector('[data-testid="map-opacity-wind"]') as HTMLInputElement;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!.call(slider, '40');
      slider.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(onFormat).toHaveBeenLastCalledWith({ basemap: 'ocean', mapOverlays: { wind: 0.4 } });
    await act(async () => (document.querySelector('[data-testid="map-overlay-wind"]') as HTMLElement).click());
    expect(onFormat).toHaveBeenLastCalledWith({ basemap: 'ocean', mapOverlays: {} });
  });

  it('opens with the saved basemap and layers', async () => {
    await render(chart({ basemap: 'satellite', mapOverlays: { wind: 0.4 } }));
    await act(async () => button()!.click());
    expect(document.querySelector('[data-testid="map-basemap-satellite"]')?.getAttribute('aria-checked')).toBe('true');
    expect((document.querySelector('[data-testid="map-opacity-wind"]') as HTMLInputElement).value).toBe('40');
  });

  it('changes only this view where the chart cannot be changed', async () => {
    await render(chart());
    await act(async () => button()!.click());
    await act(async () => (document.querySelector('[data-testid="map-basemap-ocean"]') as HTMLElement).click());
    expect(document.querySelector('[data-testid="map-basemap-ocean"]')?.getAttribute('aria-checked')).toBe('true');
  });

  it('draws GEM\'s oil and gas fields from the model, once turned on, with where each is', async () => {
    const load = vi.fn(async () => [
      { 'gem_oil_gas_fields.unit_name': 'Tupi', 'gem_oil_gas_fields.latitude': -25.4, 'gem_oil_gas_fields.longitude': -42.8, 'gem_oil_gas_fields.location': 'offshore', 'gem_oil_gas_fields.status': 'operating', 'gem_oil_gas_fields.operator': 'Petro', 'gem_oil_gas_fields.fuel_type': 'oil' },
      { 'gem_oil_gas_fields.unit_name': 'Nowhere', 'gem_oil_gas_fields.latitude': null, 'gem_oil_gas_fields.longitude': null },
      { 'gem_oil_gas_fields.unit_name': 'Urucu', 'gem_oil_gas_fields.latitude': '-4.9', 'gem_oil_gas_fields.longitude': '-65.3', 'gem_oil_gas_fields.location': 'onshore' },
    ]);
    await act(async () => root.render(createElement(MapVisual, { chart: chart(), rows: ROWS, look, load: load as any })));
    expect(load).not.toHaveBeenCalled();
    await act(async () => button()!.click());
    expect(document.body.textContent).toContain('Oil and gas fields (GEM)');
    await act(async () => (document.querySelector('[data-testid="map-overlay-oil-gas"]') as HTMLElement).click());
    const mark = host.querySelector('[data-testid="map-overlay-layer-oil-gas"]');
    expect(mark?.getAttribute('data-points')).toBe('2');
    const query = (load.mock.calls[0] as any[])[0];
    expect(query.dimensions).toEqual(expect.arrayContaining(['gem_oil_gas_fields.latitude', 'gem_oil_gas_fields.longitude', 'gem_oil_gas_fields.location']));
  });

  it('offers no model layer where the map cannot query', async () => {
    await render(chart());
    await act(async () => button()!.click());
    expect(document.querySelector('[data-testid="map-overlay-oil-gas"]')).toBeNull();
    expect(document.querySelector('[data-testid="map-overlay-wind"]')).not.toBeNull();
  });
});
