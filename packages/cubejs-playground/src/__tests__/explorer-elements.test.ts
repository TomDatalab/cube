// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';

import { newChart, parseContent, serialize } from '../pages/Explorer/dashboards';
import { readImage } from '../pages/Explorer/elements';
import {
  dashboardXml, escapeXml, parseDashboardXml, xmlFileName,
} from '../pages/Explorer/xml';

// A 1×1 transparent PNG.
const PNG = 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=';

describe('text boxes and images', () => {
  it('keep their text and image through a save, dropping links that are not web links', () => {
    const text = newChart('text', { x: 0, y: 0 }, []);
    text.element = { ...text.element!, text: 'Q4 <sales>', bold: true, fontSize: 32 };
    const image = newChart('image', { x: 4, y: 0 }, [text]);
    image.element = { ...image.element!, image: { src: `data:image/png;base64,${PNG}`, name: 'logo.png', mime: 'image/png' }, link: 'javascript:alert(1)' };
    const { charts } = parseContent(serialize([text, image]));
    expect(charts[0].element).toMatchObject({ text: 'Q4 <sales>', bold: true, fontSize: 32 });
    expect(charts[0].format.showTitle).toBe(false);
    expect(charts[1].element?.image?.name).toBe('logo.png');
    expect(charts[1].element?.link).toBe('');
  });

  it('refuse an image that is not an image data URL', () => {
    const c = parseContent(JSON.stringify({ charts: [{ visual: 'image', element: { image: { src: 'javascript:alert(1)', name: 'x' } } }] }));
    expect(c.charts[0].element?.image).toBeNull();
  });

  it('reads image files, refusing other types and large ones', async () => {
    const png = new File([Uint8Array.from(atob(PNG), (ch) => ch.charCodeAt(0))], 'logo.png', { type: 'image/png' });
    await expect(readImage(png)).resolves.toMatchObject({ name: 'logo.png', mime: 'image/png', src: expect.stringMatching(/^data:image\/png;base64,/) });
    await expect(readImage(new File(['x'], 'a.txt', { type: 'text/plain' }))).rejects.toThrow('PNG, JPEG');
    const big = new File([new Uint8Array(3 * 1024 * 1024)], 'big.png', { type: 'image/png' });
    await expect(readImage(big)).rejects.toThrow('over 2 MB');
  });
});

describe('the XML export', () => {
  it('escapes text and drops what XML cannot hold', () => {
    expect(escapeXml(`a<b>&"c'\u0001`)).toBe('a&lt;b&gt;&amp;&quot;c&apos;');
    expect(xmlFileName(' Vendas / 2026 ')).toBe('Vendas_2026.xml');
  });

  it('carries the visuals, their fields and format, and embeds the images', () => {
    const chart = newChart('line', { x: 0, y: 0 }, []);
    chart.cube = 'Orders';
    chart.wells = { axis: ['Orders.createdAt'], values: ['Orders.count'] };
    const text = newChart('text', { x: 6, y: 0 }, [chart]);
    text.element = { ...text.element!, text: 'Note & <b>' };
    const image = newChart('image', { x: 0, y: 8 }, [chart, text]);
    const long = PNG.repeat(3);
    image.element = { ...image.element!, image: { src: `data:image/png;base64,${long}`, name: 'logo.png', mime: 'image/png' }, alt: 'Bossa' };

    const xml = dashboardXml({
      name: 'Sales & Co', workspaceId: 'w1', charts: [chart, text, image], settings: { sync: true, sources: [] }, exportedAt: new Date('2026-12-03T00:00:00Z'),
    });
    const doc = new DOMParser().parseFromString(xml, 'application/xml');
    expect(doc.getElementsByTagName('parsererror')).toHaveLength(0);
    const root = doc.documentElement;
    expect(root.getAttribute('name')).toBe('Sales & Co');
    expect(root.getAttribute('exportedAt')).toBe('2026-12-03T00:00:00.000Z');
    const visuals = Array.from(doc.getElementsByTagName('visual'));
    expect(visuals.map((v) => v.getAttribute('type'))).toEqual(['line', 'text', 'image']);
    expect(visuals[0].getElementsByTagName('cube')[0].textContent).toBe('Orders');
    const wells = Array.from(visuals[0].getElementsByTagName('well')).map((w) => [w.getAttribute('id'), w.textContent?.trim()]);
    expect(wells).toEqual([['axis', 'Orders.createdAt'], ['values', 'Orders.count']]);
    expect(Array.from(visuals[0].getElementsByTagName('option')).some((o) => o.getAttribute('name') === 'curve' && o.getAttribute('value') === 'monotone')).toBe(true);
    expect(visuals[1].getElementsByTagName('text')[0].textContent).toBe('Note & <b>');
    const img = visuals[2].getElementsByTagName('image')[0];
    expect([img.getAttribute('mime'), img.getAttribute('encoding'), img.getAttribute('alt')]).toEqual(['image/png', 'base64', 'Bossa']);
    // The embedded image is the same bytes, in 76-character lines.
    expect(img.textContent!.replace(/\s/g, '')).toBe(long);
    expect(xml.split('\n').filter((l) => /^\s+[A-Za-z0-9+/=]{76}$/.test(l)).length).toBeGreaterThan(0);
  });
});

describe('the XML import', () => {
  it('reads back an export as the same dashboard', () => {
    const chart = newChart('stackedColumn', { x: 2, y: 1 }, []);
    chart.cube = 'Orders';
    chart.wells = { axis: ['Orders.city'], values: ['Orders.count', 'Orders.total'], legend: ['Orders.status'] };
    chart.time = { granularity: 'week', dateRange: 'Last 30 days', filter: 'Orders.createdAt' };
    chart.format = { ...chart.format, labels: true, yMax: 500, xInterval: 2, curve: 'step', referenceValue: null };
    const text = newChart('text', { x: 0, y: 9 }, [chart]);
    text.element = {
      ...text.element!, text: 'Line one\nLine & <two>', fontSize: 72, italic: true, effect: 'ticker', speed: 'fast', direction: 'right',
      font: 'serif', color: '#ef4444', underline: true, strike: false, case: 'upper', spacing: 'wide', lineHeight: 1.5, shadow: true,
      background: true, backgroundColor: '#123456',
    };
    const image = newChart('image', { x: 6, y: 9 }, [chart, text]);
    image.element = { ...image.element!, image: { src: `data:image/png;base64,${PNG}`, name: 'logo.png', mime: 'image/png' }, alt: 'Bossa', fit: 'cover', link: 'https://bossa.example' };

    const xml = dashboardXml({ name: 'Sales', charts: [chart, text, image], settings: { sync: false, sources: [] } });
    const back = parseDashboardXml(xml);
    expect(back.name).toBe('Sales');
    expect(back.settings).toEqual({ sync: false, sources: [], layout: 'grid' });
    expect(back.warnings).toEqual([]);
    expect(back.charts).toEqual([chart, text, image]);
  });

  it('refuses what is not a dashboard export', () => {
    expect(() => parseDashboardXml('<nope')).toThrow('not valid XML');
    expect(() => parseDashboardXml('<?xml version="1.0"?><report/>')).toThrow('not a dashboard export');
  });

  it('leaves out an image that is not an image type, or too big, with a warning', () => {
    const xml = `<?xml version="1.0"?><dashboard name="X"><visuals>
      <visual id="a" type="image" x="0" y="0" w="3" h="4"><title>Evil</title><image mime="text/html" encoding="base64">PHNjcmlwdD4=</image></visual>
      <visual id="b" type="image" x="3" y="0" w="3" h="4"><title>Big</title><image mime="image/png" encoding="base64">${'A'.repeat(3 * 1024 * 1024)}</image></visual>
      <visual id="c" type="hologram"/>
    </visuals></dashboard>`;
    const back = parseDashboardXml(xml);
    expect(back.charts.map((c) => [c.id, c.element?.image])).toEqual([['a', null], ['b', null]]);
    expect(back.warnings.join(' ')).toMatch(/over 2 MB/);
    expect(back.warnings.join(' ')).toMatch(/not a PNG/);
    expect(back.warnings.join(' ')).toMatch(/1 chart\(s\) could not be read/);
  });
});

describe('a text box\'s formatting', () => {
  it('keeps fonts, colors and styles through a save, dropping what it cannot use', () => {
    const text = newChart('text', { x: 0, y: 0 }, []);
    text.element = {
      ...text.element!, font: 'mono', color: '#19BFAD', underline: true, strike: true, case: 'capitalize', spacing: 'tight',
      lineHeight: 2, shadow: true, background: true, backgroundColor: '#000000', fontSize: 96,
    };
    expect(parseContent(serialize([text])).charts[0].element).toMatchObject({
      font: 'mono', color: '#19BFAD', underline: true, strike: true, case: 'capitalize', spacing: 'tight', lineHeight: 2, shadow: true,
      backgroundColor: '#000000', fontSize: 96,
    });
    const odd = JSON.parse(serialize([text]));
    Object.assign(odd.charts[0].element, {
      font: 'comic', color: 'red; background: url(x)', case: 'shout', spacing: 9, lineHeight: 7, backgroundColor: 'javascript:1',
    });
    expect(parseContent(JSON.stringify(odd)).charts[0].element).toMatchObject({
      font: 'sans', color: null, case: 'none', spacing: 'normal', lineHeight: 1.2, backgroundColor: null,
    });
  });
});
