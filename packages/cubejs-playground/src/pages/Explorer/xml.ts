// The dashboard as XML: its visuals, their fields and Format options, and
// its images embedded as base64 — one file that carries everything.

import {
  ChartSpec, DashboardSettings, DashboardSettings as Settings, MAX_IMAGE_BYTES, parseContent, parseDataUrl, SCHEMA,
} from './dashboards';
import { Source, parseSource } from './sources';

export function escapeXml(value: unknown): string {
  return String(value ?? '')
    // XML 1.0 has no place for most control characters.
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u0008\u000B\u000C\u000E-\u001F]/g, '')
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

const attrs = (o: Record<string, unknown>) => Object.entries(o)
  .filter(([, v]) => v !== undefined && v !== null && v !== '')
  .map(([k, v]) => ` ${k}="${escapeXml(v)}"`)
  .join('');

function chartXml(c: ChartSpec, pad: string): string {
  const lines: string[] = [];
  const { x, y, w, h } = c.layout;
  lines.push(`${pad}<visual${attrs({ id: c.id, type: c.visual, x, y, w, h })}>`);
  lines.push(`${pad}  <title>${escapeXml(c.title)}</title>`);
  if (c.cube) lines.push(`${pad}  <cube>${escapeXml(c.cube)}</cube>`);
  if (c.parent) lines.push(`${pad}  <parent${attrs({ stack: c.parent.stack, panel: c.parent.panel })}/>`);
  if (c.stack) {
    lines.push(`${pad}  <stack${attrs({ selector: c.stack.selector, active: c.stack.active })}>`);
    c.stack.panels.forEach((p) => lines.push(`${pad}    <panel${attrs({ id: p.id, icon: p.icon, layout: p.layout ?? 'grid' })}>${escapeXml(p.title)}</panel>`));
    lines.push(`${pad}  </stack>`);
  }
  const wells = Object.entries(c.wells).filter(([, f]) => f?.length);
  if (wells.length) {
    lines.push(`${pad}  <wells>`);
    wells.forEach(([id, fields]) => {
      lines.push(`${pad}    <well${attrs({ id })}>`);
      fields!.forEach((f) => lines.push(`${pad}      <field>${escapeXml(f)}</field>`));
      lines.push(`${pad}    </well>`);
    });
    lines.push(`${pad}  </wells>`);
  }
  lines.push(`${pad}  <time${attrs({ granularity: c.time.granularity, dateRange: c.time.dateRange, filter: c.time.filter })}/>`);
  lines.push(`${pad}  <format>`);
  Object.entries(c.format).forEach(([k, v]) => {
    if (v !== null) lines.push(`${pad}    <option${attrs({ name: k, value: v })}/>`);
  });
  lines.push(`${pad}  </format>`);
  if (c.element) {
    const e = c.element;
    if (c.visual === 'text') {
      lines.push(`${pad}  <text${attrs({
        ...Object.fromEntries(TEXT_ATTRS.map((a) => [a, (e as any)[a]])),
      })}>${escapeXml(e.text)}</text>`);
    }
    const data = e.image ? parseDataUrl(e.image.src) : null;
    if (c.visual === 'image' && e.image && data) {
      lines.push(`${pad}  <image${attrs({
        name: e.image.name, mime: data.mime, encoding: 'base64', alt: e.alt, fit: e.fit, link: e.link,
      })}>`);
      // Base64 in 76-character lines, as MIME has it.
      for (let i = 0; i < data.base64.length; i += 76) lines.push(`${pad}    ${data.base64.slice(i, i + 76)}`);
      lines.push(`${pad}  </image>`);
    }
  }
  lines.push(`${pad}</visual>`);
  return lines.join('\n');
}

// A text box's look, as attributes of its <text>.
const TEXT_ATTRS = [
  'fontSize', 'bold', 'italic', 'align', 'valign', 'tone', 'background', 'effect', 'speed', 'direction',
  'font', 'color', 'underline', 'strike', 'case', 'spacing', 'lineHeight', 'shadow', 'backgroundColor',
] as const;

export function dashboardXml(d: {
  name: string; workspaceId?: string; charts: ChartSpec[]; settings: DashboardSettings; exportedAt?: Date;
}): string {
  const at = (d.exportedAt ?? new Date()).toISOString();
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    `<dashboard${attrs({ schema: SCHEMA, name: d.name, workspace: d.workspaceId, exportedAt: at })}>`,
    `  <settings${attrs({ sync: d.settings.sync, layout: d.settings.layout ?? 'grid' })}/>`,
    ...(d.settings.sources.length ? [
      '  <sources>',
      ...d.settings.sources.map((s) => {
        const head = `    <source${attrs({ id: s.id, name: s.name, connection: s.connection, table: s.table })}>`;
        const cols = s.columns.map((c) => `      <column${attrs({ name: c.name, kind: c.kind })}/>`);
        const sql = s.sql !== undefined ? [`      <sql>${escapeXml(s.sql)}</sql>`] : [];
        return [head, ...cols, ...sql, '    </source>'].join('\n');
      }),
      '  </sources>',
    ] : []),
    '  <visuals>',
    ...d.charts.map((c) => chartXml(c, '    ')),
    '  </visuals>',
    '</dashboard>',
    '',
  ].join('\n');
}

/** A file name for the export: the dashboard's, safe on every system. */
export const xmlFileName = (name: string) => `${(name.trim() || 'dashboard').replace(/[^\w.-]+/g, '_').slice(0, 80)}.xml`;

/** Hands the browser the XML as a file. */
export function downloadXml(xml: string, fileName: string) {
  const url = URL.createObjectURL(new Blob([xml], { type: 'application/xml' }));
  const a = document.createElement('a');
  a.href = url;
  a.download = fileName;
  document.body.appendChild(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

// ---- Import ----

// An export of a few logos is well under this; past it, something else.
export const MAX_XML_BYTES = 40 * 1024 * 1024;

/** An attribute's text as the type it was written from: booleans, numbers, the rest as text. */
function typed(value: string | null): unknown {
  if (value === null) return undefined;
  if (value === 'true') return true;
  if (value === 'false') return false;
  if (/^-?\d+(\.\d+)?$/.test(value)) return Number(value);
  return value;
}

const children = (el: Element | null | undefined, tag: string) => (el ? Array.from(el.children).filter((c) => c.tagName === tag) : []);
const child = (el: Element | null | undefined, tag: string) => children(el, tag)[0];

/**
 * A dashboard exported by `dashboardXml`, read back: what does not fit is
 * left out with a warning, exactly as a saved dashboard is opened.
 */
export function parseDashboardXml(text: string): { name: string; settings: Settings; charts: ReturnType<typeof parseContent>['charts']; warnings: string[] } {
  if (text.length > MAX_XML_BYTES) throw new Error('The file is too large for a dashboard');
  const doc = new DOMParser().parseFromString(text, 'application/xml');
  if (doc.getElementsByTagName('parsererror').length) throw new Error('The file is not valid XML');
  const root = doc.documentElement;
  if (root.tagName !== 'dashboard') throw new Error('The file is not a dashboard export');
  const warnings: string[] = [];

  const raw = children(child(root, 'visuals'), 'visual').map((v) => {
    const wells: Record<string, string[]> = {};
    children(child(v, 'wells'), 'well').forEach((w) => {
      const id = w.getAttribute('id');
      if (id) wells[id] = children(w, 'field').map((f) => (f.textContent ?? '').trim()).filter(Boolean);
    });
    const format: Record<string, unknown> = {};
    children(child(v, 'format'), 'option').forEach((o) => {
      const k = o.getAttribute('name');
      if (k) format[k] = typed(o.getAttribute('value'));
    });
    const time = child(v, 'time');
    const chart: Record<string, unknown> = {
      id: v.getAttribute('id') ?? undefined,
      visual: v.getAttribute('type') ?? undefined,
      title: child(v, 'title')?.textContent ?? undefined,
      cube: child(v, 'cube')?.textContent ?? undefined,
      layout: {
        x: typed(v.getAttribute('x')), y: typed(v.getAttribute('y')), w: typed(v.getAttribute('w')), h: typed(v.getAttribute('h')),
      },
      wells,
      time: time ? {
        granularity: time.getAttribute('granularity') ?? undefined,
        dateRange: time.getAttribute('dateRange') ?? undefined,
        filter: time.getAttribute('filter') ?? undefined,
      } : undefined,
      format,
    };
    const parent = child(v, 'parent');
    if (parent) chart.parent = { stack: parent.getAttribute('stack') ?? '', panel: parent.getAttribute('panel') ?? '' };
    const stack = child(v, 'stack');
    if (stack) {
      chart.stack = {
        selector: stack.getAttribute('selector') ?? undefined,
        active: stack.getAttribute('active') ?? undefined,
        panels: children(stack, 'panel').map((p) => ({
          id: p.getAttribute('id') ?? '', icon: p.getAttribute('icon') ?? 'none', layout: p.getAttribute('layout') ?? 'grid', title: p.textContent ?? '',
        })),
      };
    }
    const t = child(v, 'text');
    const img = child(v, 'image');
    if (t || img) {
      const element: Record<string, unknown> = {};
      if (t) {
        TEXT_ATTRS.forEach((a) => {
          element[a] = typed(t.getAttribute(a));
        });
        element.text = t.textContent ?? '';
      }
      if (img) {
        const base64 = (img.textContent ?? '').replace(/\s/g, '');
        const mime = img.getAttribute('mime') ?? '';
        if (base64.length * 0.75 > MAX_IMAGE_BYTES) {
          warnings.push(`The image ${img.getAttribute('name') ?? ''} is over 2 MB and was left out.`);
        } else {
          element.image = { src: `data:${mime};base64,${base64}`, name: img.getAttribute('name') ?? 'image' };
        }
        element.alt = img.getAttribute('alt') ?? '';
        element.fit = img.getAttribute('fit') ?? undefined;
        element.link = img.getAttribute('link') ?? '';
      }
      chart.element = element;
    }
    return chart;
  });

  const { charts, warning } = parseContent(JSON.stringify({ charts: raw }));
  if (warning) warnings.push(warning);
  // An image that came in but did not survive the checks (not an image type).
  raw.forEach((r) => {
    const want = (r.element as any)?.image;
    const got = charts.find((c) => c.id === r.id)?.element?.image;
    if (want && !got) warnings.push(`An image of "${r.title ?? ''}" is not a PNG, JPEG, GIF, WebP or SVG and was left out.`);
  });
  const sync = child(root, 'settings')?.getAttribute('sync');
  const layout = child(root, 'settings')?.getAttribute('layout') === 'free' ? 'free' as const : 'grid' as const;
  const rawSources = children(child(root, 'sources'), 'source').map((s) => ({
    id: s.getAttribute('id') ?? undefined,
    name: s.getAttribute('name') ?? undefined,
    connection: s.getAttribute('connection') ?? undefined,
    table: s.getAttribute('table') ?? undefined,
    sql: child(s, 'sql')?.textContent ?? undefined,
    columns: children(s, 'column').map((c) => ({ name: c.getAttribute('name') ?? '', kind: c.getAttribute('kind') ?? 'text' })),
  }));
  const sources = rawSources.map(parseSource).filter((x): x is Source => x != null);
  if (sources.length < rawSources.length) warnings.push(`${rawSources.length - sources.length} data source(s) could not be read and were left out.`);
  return {
    name: (root.getAttribute('name') ?? '').trim() || 'Imported dashboard',
    settings: { sync: sync !== 'false', sources, layout },
    charts,
    warnings,
  };
}

/** The text of a file the user picked. */
export function readTextFile(file: File): Promise<string> {
  if (file.size > MAX_XML_BYTES) return Promise.reject(new Error('The file is too large for a dashboard'));
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(new Error('Could not read the file'));
    reader.onload = () => resolve(String(reader.result));
    reader.readAsText(file);
  });
}
