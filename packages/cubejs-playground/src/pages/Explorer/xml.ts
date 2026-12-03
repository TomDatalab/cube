// The dashboard as XML: its visuals, their fields and Format options, and
// its images embedded as base64 — one file that carries everything.

import { ChartSpec, DashboardSettings, parseDataUrl, SCHEMA } from './dashboards';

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
        fontSize: e.fontSize, bold: e.bold, italic: e.italic, align: e.align, valign: e.valign, tone: e.tone, background: e.background,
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

export function dashboardXml(d: {
  name: string; workspaceId?: string; charts: ChartSpec[]; settings: DashboardSettings; exportedAt?: Date;
}): string {
  const at = (d.exportedAt ?? new Date()).toISOString();
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    `<dashboard${attrs({ schema: SCHEMA, name: d.name, workspace: d.workspaceId, exportedAt: at })}>`,
    `  <settings${attrs({ sync: d.settings.sync })}/>`,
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
