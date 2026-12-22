// @vitest-environment jsdom
import { createElement, act } from 'react';
import { createRoot } from 'react-dom/client';
import { MemoryRouter } from 'react-router-dom';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

vi.mock('../shared/auth', () => ({
  authHeaders: () => ({ Authorization: 'session' }),
  onUnauthorized: () => undefined,
  WORKSPACE_HEADER: 'X-Cube-Workspace',
}));
vi.mock('../shared/helpers', () => ({ sessionFetchJson: vi.fn() }));
vi.mock('../components/kit', async (load) => ({ ...(await load<any>()), notify: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));

// eslint-disable-next-line import/first
import { applyLayout, DashboardEditor } from '../pages/Explorer/DashboardEditor';
// eslint-disable-next-line import/first
import { newChart, serialize } from '../pages/Explorer/dashboards';

const META = {
  cubes: [{
    name: 'Orders',
    title: 'Orders',
    measures: [{ name: 'Orders.count', title: 'Count', type: 'count' }],
    dimensions: [{ name: 'Orders.status', title: 'Status', type: 'string' }],
  }],
};

const answer = (status: number, body: any) => Promise.resolve({ status, ok: status < 400, json: () => Promise.resolve(body) } as any);

function object(canWrite: boolean, charts = serialize([])) {
  return {
    id: 'd1', workspaceId: 'ws-1', type: 'dashboard', name: 'Sales', version: 3, encoding: 'utf8', content: charts, canWrite,
  };
}

describe('DashboardEditor', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let fetchMock: ReturnType<typeof vi.fn>;
  let saveStatus = 200;

  beforeEach(() => {
    (globalThis as any).ResizeObserver = class { observe() {} unobserve() {} disconnect() {} };
    saveStatus = 200;
    fetchMock = vi.fn((url: string, init: any = {}) => {
      if (url === '/cube/v1/meta') return answer(200, META);
      if (url === '/cube/v1/objects/d1' && init.method === 'PUT') {
        return saveStatus === 200 ? answer(200, { version: 4 }) : answer(saveStatus, { error: 'stale' });
      }
      if (url === '/cube/v1/objects/d1') return answer(200, (globalThis as any).__object);
      return answer(404, { error: `unexpected ${url}` });
    });
    vi.stubGlobal('fetch', fetchMock);
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
    vi.unstubAllGlobals();
  });

  async function render(obj: any) {
    (globalThis as any).__object = obj;
    await act(async () => {
      root.render(createElement(MemoryRouter, null, createElement(DashboardEditor, { basePath: '/cube', id: 'd1' })));
    });
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
  }

  const q = (sel: string) => host.querySelector(sel) as HTMLElement | null;

  // A dashboard opens with its panes closed; the toolbar buttons open them.
  async function openPanes() {
    for (const label of ['Visualizations pane', 'Data pane']) {
      const button = q(`button[aria-label="${label}"]`) as HTMLButtonElement;
      if (button.getAttribute('aria-pressed') !== 'true') await act(async () => button.click());
    }
  }

  it('adds a visual from the Visualizations pane and saves it with the opened version', async () => {
    await render(object(true));
    expect(q('[data-testid="unsaved"]')).toBeNull();
    // Both panes start closed.
    expect(q('[data-testid="pane-visualizations"]')).toBeNull();
    expect(q('[data-testid="pane-data"]')).toBeNull();
    await openPanes();
    expect(q('[data-testid="pane-visualizations"]')).not.toBeNull();
    expect(q('[data-testid="pane-data"]')).not.toBeNull();

    await act(async () => q('[data-testid="visual-card"]')!.click());
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
    // The new visual is selected, its Build tab open.
    expect(q('[data-testid="pane-build"]')?.textContent).toContain('Fields');

    await act(async () => q('[data-testid="save-dashboard"]')!.click());
    const put = fetchMock.mock.calls.find(([, init]) => init?.method === 'PUT')!;
    const body = JSON.parse(put[1].body);
    expect(body.version).toBe(3);
    expect(body.name).toBe('Sales');
    expect(JSON.parse(body.content).charts.map((c: any) => c.visual)).toEqual(['card']);
    expect(q('[data-testid="unsaved"]')).toBeNull();
  });

  it('lays a free dashboard out with its visuals over each other, in their order, and saves the choice', async () => {
    const base = newChart('text', {}, []);
    const under = { ...base, id: 'under', layout: { x: 0, y: 0, w: 12, h: 10 }, format: { ...base.format, z: 0, card: 'none' as const, showTitle: false } };
    const over = { ...base, id: 'over', layout: { x: 0, y: 0, w: 3, h: 6 }, format: { ...base.format, z: 2, card: 'translucent' as const } };
    await render(object(true, serialize([under, over] as any, { sync: true, sources: [], layout: 'free' })));
    const card = (id: string) => q(`[data-testid="chart-${id}"]`)!;
    expect(card('over').style.zIndex).toBe('2');
    expect(card('over').dataset.card).toBe('translucent');
    // With no card and no title, the visual fills its whole box (e.g. a map under the others).
    expect(card('under').querySelector('[data-testid="chart-body"]')!.getAttribute('data-bleed')).toBe('true');
    expect(card('over').querySelector('[data-testid="chart-body"]')!.getAttribute('data-bleed')).toBeNull();
    // A see-through card with no title keeps its margin, but no empty header row over it.
    expect(card('under').querySelector('[data-testid="chart-header"]')!.getAttribute('data-floating')).toBe('true');
    expect(card('over').querySelector('[data-testid="chart-header"]')!.getAttribute('data-floating')).toBe(String(!card('over').querySelector('[data-testid="chart-title"]')));
    // Both stay where they were put: a free canvas does not pack them apart.
    expect(card('over').style.transform).toBe(card('under').style.transform);
    const toggle = q('[data-testid="free-layout"]')!;
    expect(toggle.getAttribute('aria-pressed')).toBe('true');
    await act(async () => toggle.click());
    expect(toggle.getAttribute('aria-pressed')).toBe('false');
    expect(card('over').style.zIndex).toBe('');
    await act(async () => toggle.click());
    await act(async () => q('[data-testid="save-dashboard"]')!.click());
    const put = fetchMock.mock.calls.find(([u, init]: any) => u === '/cube/v1/objects/d1' && init?.method === 'PUT');
    expect(JSON.parse(JSON.parse(put![1].body).content).settings.layout).toBe('free');
  });

  it('shows the whole dashboard on the screen, with nothing to edit, and back', async () => {
    const chart = { ...newChart('text', {}, []), id: 'c1' };
    await render(object(true, serialize([chart])));
    const canvas = () => q('.dashboard-canvas')!;
    const button = q('[data-testid="dashboard-fullscreen"]')!;
    // Before Export, in the ribbon, for readers too.
    expect(button.nextElementSibling?.getAttribute('data-testid')).toBe('export-xml');
    // The browser's full screen of the canvas, when it allows it.
    const request = vi.fn(function (this: HTMLElement) {
      Object.defineProperty(document, 'fullscreenElement', { configurable: true, value: this });
      document.dispatchEvent(new Event('fullscreenchange'));
      return Promise.resolve();
    });
    (HTMLElement.prototype as any).requestFullscreen = request;
    (document as any).exitFullscreen = vi.fn(() => {
      Object.defineProperty(document, 'fullscreenElement', { configurable: true, value: null });
      document.dispatchEvent(new Event('fullscreenchange'));
      return Promise.resolve();
    });
    await act(async () => button.click());
    expect(request.mock.contexts[0]).toBe(canvas());
    expect(canvas().dataset.presenting).toBe('screen');
    expect(q('[aria-label="Move visual"]')).toBeNull();
    expect(q('[aria-label="Remove visual"]')).toBeNull();
    expect(q('[data-testid="chart-fullscreen"]')).toBeNull();
    expect(q('[aria-label="Focus mode"]')).toBeNull();
    await act(async () => q('[data-testid="dashboard-exit-fullscreen"]')!.click());
    expect(canvas().dataset.presenting).toBeUndefined();
    expect(q('[aria-label="Remove visual"]')).not.toBeNull();
    // When the browser refuses it: the dashboard covers the page; Esc leaves.
    (HTMLElement.prototype as any).requestFullscreen = vi.fn(() => Promise.reject(new Error('denied')));
    await act(async () => button.click());
    expect(canvas().dataset.presenting).toBe('page');
    await act(async () => { document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); });
    expect(canvas().dataset.presenting).toBeUndefined();
    delete (HTMLElement.prototype as any).requestFullscreen;
    delete (document as any).exitFullscreen;
    Object.defineProperty(document, 'fullscreenElement', { configurable: true, value: null });
  });

  it('says so when someone saved first, without overwriting', async () => {
    saveStatus = 409;
    await render(object(true));
    await openPanes();
    await act(async () => q('[data-testid="visual-column"]')!.click());
    await act(async () => q('[data-testid="save-dashboard"]')!.click());
    expect(q('[data-testid="save-conflict"]')?.textContent).toContain('Nothing was overwritten');
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
  });

  it('opens read only for a viewer', async () => {
    const chart = newChart('table', { x: 0, y: 0 }, []);
    await render(object(false, serialize([chart])));
    expect(host.textContent).toContain('Read only');
    expect(q('[data-testid="pane-visualizations"]')).toBeNull();
    expect(q('[data-testid="pane-data"]')).toBeNull();
    expect(q('[data-testid="save-dashboard"]')).toBeNull();
    expect((q('input[aria-label="Dashboard name"]') as HTMLInputElement).disabled).toBe(true);
    expect(q(`[data-testid="chart-${chart.id}"]`)).not.toBeNull();
  });

  it('ticks a field in the Data pane into the selected visual, and loads it', async () => {
    const chart = newChart('column', { x: 0, y: 0 }, []);
    chart.cube = 'Orders';
    await render(object(true, serialize([chart])));
    await openPanes();

    await act(async () => q(`[data-testid="chart-${chart.id}"]`)!.click());
    expect(q('[data-testid="pane-build"]')).not.toBeNull();
    await act(async () => (q('[data-testid="field-Orders.count"] button[role="checkbox"]') as HTMLButtonElement).click());
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    expect(q('[data-testid="well-values"] [data-testid="chip-Orders.count"]')).not.toBeNull();
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
    const load = fetchMock.mock.calls.find(([url]) => url === '/cube/v1/load');
    expect(JSON.parse(load![1].body).query.measures).toEqual(['Orders.count']);
  });

  it('closes the Visualizations pane, and opens it again from its toolbar button or a chart\'s ear', async () => {
    const chart = newChart('column', { x: 0, y: 0 }, []);
    await render(object(true, serialize([chart])));
    const toggle = () => q('button[aria-label="Visualizations pane"]') as HTMLButtonElement;
    expect(q('[data-testid="pane-visualizations"]')).toBeNull();
    expect(toggle().getAttribute('aria-pressed')).toBe('false');
    await act(async () => toggle().click());
    expect(q('[data-testid="pane-visualizations"]')).not.toBeNull();
    expect(toggle().getAttribute('aria-pressed')).toBe('true');

    await act(async () => (q('[data-testid="pane-visualizations"] button[aria-label="Close Visualizations"]') as HTMLButtonElement).click());
    expect(q('[data-testid="pane-visualizations"]')).toBeNull();
    expect(toggle().getAttribute('aria-pressed')).toBe('false');

    await act(async () => toggle().click());
    expect(q('[data-testid="pane-visualizations"]')).not.toBeNull();

    // Closed again, a chart's Format ear brings it back on that tab.
    await act(async () => toggle().click());
    expect(q('[data-testid="pane-visualizations"]')).toBeNull();
    await act(async () => (q(`[data-testid="chart-${chart.id}"] [data-testid="ear-format"]`) as HTMLButtonElement).click());
    expect(q('[data-testid="pane-visualizations"]')).not.toBeNull();
    expect(q('[data-testid="pane-format"]')).not.toBeNull();
  });

  it('turns the selected visual into another, keeping its fields', async () => {
    const chart = newChart('column', { x: 0, y: 0 }, []);
    chart.cube = 'Orders';
    chart.wells = { axis: ['Orders.status'], values: ['Orders.count'] };
    await render(object(true, serialize([chart])));
    await openPanes();
    await act(async () => q(`[data-testid="chart-${chart.id}"]`)!.click());
    await act(async () => q('[data-testid="visual-donut"]')!.click());
    expect(q('[data-testid="visual-donut"]')?.getAttribute('aria-selected')).toBe('true');
    expect(q('[data-testid="pane-build"]')?.textContent).toContain('Donut chart');
    expect(q('[data-testid="well-axis"] [data-testid="chip-Orders.status"]')).not.toBeNull();
  });

  it('turns the selected visual into a gallery example', async () => {
    const chart = newChart('column', { x: 0, y: 0 }, []);
    await render(object(true, serialize([chart])));
    await openPanes();
    await act(async () => q(`[data-testid="chart-${chart.id}"]`)!.click());
    await act(async () => q('[data-testid="gallery-examples"]')!.click());
    expect(q('[data-testid="example-group-Line"]')?.getAttribute('title')).toBe('Line');
    // The tab names the gallery, no library.
    expect(q('[data-testid="gallery-examples"]')?.getAttribute('title')).toBe('Chart examples (112)');
    await act(async () => q('[data-testid="example-Tick Interval"]')!.click());
    expect(q(`[data-testid="chart-${chart.id}"]`)?.textContent).toContain('Tick Interval');
    expect(q('[data-testid="visual-line"]')?.getAttribute('aria-selected')).toBe('true');
    await act(async () => q('[data-testid="tab-format"]')!.click());
    expect(q('[data-testid="format-x-interval"]')?.textContent).toContain('Keep both ends');
  });

  it('keeps the big data visuals in a tab of their own', async () => {
    await render(object(true));
    await openPanes();
    const shown = (id: string) => {
      const b = q(`[data-testid="visual-${id}"]`);
      return Boolean(b && !b.closest('.tw\\:hidden'));
    };
    expect(shown('line')).toBe(true);
    expect(shown('bigLine')).toBe(false);
    expect(q('[data-testid="gallery-bigData"]')?.getAttribute('title')).toBe('Big data (uPlot: hundreds of thousands of points)');
    await act(async () => q('[data-testid="gallery-bigData"]')!.click());
    expect(q('[data-testid="gallery-bigData"]')?.getAttribute('aria-selected')).toBe('true');
    ['bigLine', 'bigArea', 'bigScatter', 'bigColumn'].forEach((v) => expect(shown(v)).toBe(true));
    expect(shown('line')).toBe(false);
    await act(async () => q('[data-testid="visual-bigLine"]')!.click());
    expect(q('[data-testid="visual-bigLine"]')?.getAttribute('aria-selected')).toBe('true');
    // Format offers what uPlot draws: the title and the colors.
    await act(async () => q('[data-testid="tab-format"]')!.click());
    const format = q('[data-testid="pane-visualizations"]')!.textContent ?? '';
    expect(format).toContain('Title');
    expect(format).toContain('Colors');
    ['Legend', 'Data labels', 'Animation', 'Axes'].forEach((s) => expect(format).not.toContain(s));
  });

  it('adds a text box, styles it in Format, and exports the dashboard as XML', async () => {
    await render(object(true));
    await openPanes();
    await act(async () => q('[data-testid="visual-text"]')!.click());
    expect(q('[data-testid="pane-format"]')).not.toBeNull();
    const input = q('[data-testid="element-text-input"]') as HTMLTextAreaElement;
    await act(async () => {
      const set = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
      set.call(input, 'Hello board');
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    expect(q('[data-testid="element-text"]')?.textContent).toBe('Hello board');

    let saved: Blob | null = null;
    (URL as any).createObjectURL = (b: Blob) => {
      saved = b;
      return 'blob:x';
    };
    (URL as any).revokeObjectURL = () => undefined;
    const clicked = vi.spyOn(HTMLAnchorElement.prototype, 'click').mockImplementation(() => undefined);
    await act(async () => q('[data-testid="export-xml"]')!.click());
    expect(clicked).toHaveBeenCalled();
    clicked.mockRestore();
    const xml = await new Promise<string>((resolve) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result));
      reader.readAsText(saved as unknown as Blob);
    });
    expect(xml).toContain('<dashboard schema="2" name="Sales"');
    expect(xml).toContain('>Hello board</text>');
  });

  it('formats a visual in the Format tab', async () => {
    const chart = newChart('line', { x: 0, y: 0 }, []);
    await render(object(true, serialize([chart])));
    await openPanes();
    await act(async () => q(`[data-testid="chart-${chart.id}"]`)!.click());
    await act(async () => q('[data-testid="tab-format"]')!.click());
    const animate = q('[data-testid="format-animate"]') as HTMLButtonElement;
    expect(animate.getAttribute('aria-checked')).toBe('true');
    await act(async () => animate.click());
    expect(animate.getAttribute('aria-checked')).toBe('false');
    expect(q('[data-testid="unsaved"]')).not.toBeNull();
  });

  it('shows a dashboard it cannot open', async () => {
    fetchMock.mockImplementation(() => answer(404, { error: 'object not found' }));
    await render(null);
    expect(q('[data-testid="editor-error"]')?.textContent).toBe('object not found');
  });
});

describe('applyLayout', () => {
  it('keeps the same array when nothing moved, else the new positions', () => {
    const chart = newChart('bar', { x: 0, y: 0 }, []);
    const charts = [chart];
    expect(applyLayout(charts, [{ i: chart.id, x: 0, y: 0, w: 6, h: 8 }])).toBe(charts);
    expect(applyLayout(charts, [{ i: chart.id, x: 6, y: 2, w: 4, h: 5 }])[0].layout).toEqual({ x: 6, y: 2, w: 4, h: 5 });
  });

});
