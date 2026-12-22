// A pipeline as XML (`urn:cube:pipeline:1`), as the server exports and
// imports it: the editor writes the open pipeline (saved or not) and reads an
// export into it. A config maps to `<property>`s: objects nest them
// (`type="object"`, optional on read), arrays are `type="list"` of `<item>`,
// scalars carry `type` (`string` by default, `number`, `boolean`, `null`).

import { normalizeDefinition } from './graph';
import type { PipelineDefinition, PipelineSchedule } from './types';

export const XML_NS = 'urn:cube:pipeline:1';

const esc = (text: string) => text.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
const attr = (text: string) => esc(text).replace(/"/g, '&quot;');

function valueXml(tag: string, name: string | null, value: unknown, indent: string): string {
  const named = name == null ? '' : ` name="${attr(name)}"`;
  if (value === null || value === undefined) {
    return `${indent}<${tag}${named} type="null"/>`;
  }
  if (Array.isArray(value)) {
    if (!value.length) {
      return `${indent}<${tag}${named} type="list"/>`;
    }
    const items = value.map((v) => valueXml('item', null, v, `${indent}  `)).join('\n');
    return `${indent}<${tag}${named} type="list">\n${items}\n${indent}</${tag}>`;
  }
  if (typeof value === 'object') {
    const entries = Object.entries(value as Record<string, unknown>);
    if (!entries.length) {
      return `${indent}<${tag}${named} type="object"/>`;
    }
    const inner = entries.map(([k, v]) => valueXml('property', k, v, `${indent}  `)).join('\n');
    return `${indent}<${tag}${named} type="object">\n${inner}\n${indent}</${tag}>`;
  }
  if (typeof value === 'number') {
    return `${indent}<${tag}${named} type="number">${value}</${tag}>`;
  }
  if (typeof value === 'boolean') {
    return `${indent}<${tag}${named} type="boolean">${value}</${tag}>`;
  }
  return `${indent}<${tag}${named}>${esc(String(value))}</${tag}>`;
}

const properties = (values: Record<string, unknown>, indent: string) => Object.entries(values)
  .map(([k, v]) => valueXml('property', k, v, indent)).join('\n');

export type PipelineXml = {
  id?: string;
  name: string;
  description: string;
  version?: number;
  definition: PipelineDefinition;
  schedule?: PipelineSchedule | null;
};

export function pipelineToXml(p: PipelineXml): string {
  const d = p.definition;
  const head = [
    `xmlns="${XML_NS}"`,
    p.id ? `id="${attr(p.id)}"` : null,
    `name="${attr(p.name)}"`,
    `mode="${d.mode}"`,
    p.version != null ? `version="${p.version}"` : null,
  ].filter(Boolean).join(' ');
  const lines = ['<?xml version="1.0" encoding="UTF-8"?>', `<pipeline ${head}>`];
  lines.push(`  <description>${esc(p.description ?? '')}</description>`);
  lines.push(`  <settings>\n${properties(d.settings, '    ')}\n  </settings>`);
  lines.push(`  <streaming>\n${properties(d.streaming, '    ')}\n  </streaming>`);
  if (d.parameters.length) {
    lines.push('  <parameters>');
    d.parameters.forEach((x) => lines.push(`    <parameter name="${attr(x.name)}" default="${attr(x.default ?? '')}"/>`));
    lines.push('  </parameters>');
  } else {
    lines.push('  <parameters/>');
  }
  lines.push('  <components>');
  d.nodes.forEach((n) => {
    const open = `    <component id="${attr(n.id)}" type="${attr(n.type)}" name="${attr(n.name)}" x="${Math.round(n.position.x)}" y="${Math.round(n.position.y)}"`;
    const body = properties(n.config, '      ');
    lines.push(body ? `${open}>\n${body}\n    </component>` : `${open}/>`);
  });
  lines.push('  </components>');
  lines.push('  <links>');
  d.edges.forEach((e) => lines.push(`    <link id="${attr(e.id)}" from="${attr(e.from)}" fromPort="${attr(e.fromPort)}" to="${attr(e.to)}" toPort="${attr(e.toPort)}"/>`));
  lines.push('  </links>');
  const s = p.schedule;
  if (s) {
    const a = [
      `kind="${s.kind}"`,
      s.everyMinutes != null ? `everyMinutes="${s.everyMinutes}"` : null,
      s.at ? `at="${attr(s.at)}"` : null,
      s.days?.length ? `days="${s.days.join(',')}"` : null,
      s.timezone ? `timezone="${attr(s.timezone)}"` : null,
      `enabled="${s.enabled}"`,
    ].filter(Boolean).join(' ');
    lines.push(`  <schedule ${a}/>`);
  }
  lines.push('</pipeline>');
  return `${lines.join('\n')}\n`;
}

const children = (el: Element, name: string) => Array.from(el.children).filter((c) => c.localName === name);
const child = (el: Element, name: string) => children(el, name)[0] ?? null;

function readValue(el: Element): unknown {
  const type = el.getAttribute('type');
  if (type === 'null') {
    return null;
  }
  if (type === 'list') {
    return children(el, 'item').map(readValue);
  }
  const props = children(el, 'property');
  if (type === 'object' || props.length) {
    return readProperties(el);
  }
  const text = el.textContent ?? '';
  if (type === 'number') {
    return Number(text);
  }
  if (type === 'boolean') {
    return text.trim() === 'true';
  }
  return text;
}

function readProperties(el: Element | null): Record<string, any> {
  const out: Record<string, any> = {};
  if (el) {
    children(el, 'property').forEach((p) => {
      out[p.getAttribute('name') ?? ''] = readValue(p);
    });
  }
  return out;
}

export function pipelineFromXml(text: string): PipelineXml {
  const doc = new DOMParser().parseFromString(text, 'application/xml');
  if (doc.getElementsByTagName('parsererror').length) {
    throw new Error('The file is not valid XML');
  }
  const root = doc.documentElement;
  if (!root || root.localName !== 'pipeline') {
    throw new Error('Not a pipeline export');
  }
  const mode = root.getAttribute('mode') === 'streaming' ? 'streaming' : 'batch';
  const components = child(root, 'components');
  const links = child(root, 'links');
  const settings = child(root, 'settings');
  const streaming = child(root, 'streaming');
  const definition = normalizeDefinition({
    mode,
    nodes: (components ? children(components, 'component') : []).map((c) => ({
      id: c.getAttribute('id') ?? '',
      type: c.getAttribute('type') ?? '',
      name: c.getAttribute('name') ?? '',
      position: { x: Number(c.getAttribute('x') ?? 0), y: Number(c.getAttribute('y') ?? 0) },
      config: readProperties(c),
    })),
    edges: (links ? children(links, 'link') : []).map((l, i) => ({
      id: l.getAttribute('id') ?? `e${i + 1}`,
      from: l.getAttribute('from') ?? '',
      fromPort: l.getAttribute('fromPort') ?? 'out',
      to: l.getAttribute('to') ?? '',
      toPort: l.getAttribute('toPort') ?? 'in',
    })),
    settings: settings ? readProperties(settings) as any : undefined,
    streaming: streaming ? readProperties(streaming) as any : undefined,
    parameters: (child(root, 'parameters') ? children(child(root, 'parameters')!, 'parameter') : [])
      .map((p) => ({ name: p.getAttribute('name') ?? '', default: p.getAttribute('default') ?? '' })),
  });
  const s = child(root, 'schedule');
  const schedule: PipelineSchedule | null = s ? {
    kind: (s.getAttribute('kind') ?? 'daily') as PipelineSchedule['kind'],
    ...(s.getAttribute('everyMinutes') ? { everyMinutes: Number(s.getAttribute('everyMinutes')) } : {}),
    ...(s.getAttribute('at') ? { at: s.getAttribute('at')! } : {}),
    ...(s.getAttribute('days') ? { days: s.getAttribute('days')!.split(',').map(Number) } : {}),
    ...(s.getAttribute('timezone') ? { timezone: s.getAttribute('timezone')! } : {}),
    enabled: s.getAttribute('enabled') !== 'false',
  } : null;
  const version = root.getAttribute('version');
  return {
    id: root.getAttribute('id') ?? undefined,
    name: root.getAttribute('name') ?? 'Imported pipeline',
    description: child(root, 'description')?.textContent ?? '',
    ...(version ? { version: Number(version) } : {}),
    definition,
    schedule,
  };
}
