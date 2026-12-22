// Pure functions over a pipeline definition: adding, connecting and removing
// nodes, ports, layout, what feeds a node, and the checks before a run. Every
// function returns a new definition; none changes the one it is given.

import {
  AFTER_PORT, componentOf, CONTAINER, DONE_PORT, FieldSpec, isControlLink, isRowless, isSink, isSource,
} from './catalog';
import type {
  PipelineDefinition, PipelineEdge, PipelineMode, PipelineNode, Problem,
} from './types';

export function newDefinition(mode: PipelineMode = 'batch'): PipelineDefinition {
  return {
    version: 1,
    mode,
    nodes: [],
    edges: [],
    settings: {
      threads: 0, memoryLimitMb: 0, timeoutSeconds: 3600, maxSourceRows: 5000000, metrics: 'fast',
    },
    streaming: { windowSeconds: 10, maxRuntimeMinutes: 0, maxBufferedEvents: 1000000 },
    parameters: [],
  };
}

/** A definition from the server, with what an older or partial one lacks. */
export function normalizeDefinition(raw: Partial<PipelineDefinition> | null | undefined): PipelineDefinition {
  const base = newDefinition(raw?.mode ?? 'batch');
  return {
    ...base,
    ...raw,
    version: 1,
    nodes: orderParentsFirst((raw?.nodes ?? []).map((n) => ({ ...n, position: n.position ?? { x: 0, y: 0 }, config: n.config ?? {} }))),
    edges: uniqueEdgeIds((raw?.edges ?? []).map((e) => ({ ...e, fromPort: e.fromPort || 'out', toPort: e.toPort || 'in' }))),
    settings: { ...base.settings, ...(raw?.settings ?? {}) },
    streaming: { ...base.streaming, ...(raw?.streaming ?? {}) },
    parameters: raw?.parameters ?? [],
  };
}

// A definition written by hand or through the API may leave edge ids out:
// each edge gets one of its own (the canvas keys edges by id).
function uniqueEdgeIds(edges: PipelineEdge[]): PipelineEdge[] {
  const taken = new Set<string>();
  return edges.map((e) => {
    let id = e.id;
    if (!id || taken.has(id)) {
      const base = `e_${e.from}_${e.fromPort}_${e.to}_${e.toPort}`;
      id = base;
      for (let i = 2; taken.has(id); i += 1) id = `${base}_${i}`;
    }
    taken.add(id);
    return id === e.id ? e : { ...e, id };
  });
}

function freshId(prefix: string, taken: Set<string>): string {
  let i = taken.size + 1;
  while (taken.has(`${prefix}${i}`)) {
    i += 1;
  }
  return `${prefix}${i}`;
}

function freshName(label: string, nodes: PipelineNode[]): string {
  const names = new Set(nodes.map((n) => n.name));
  if (!names.has(label)) {
    return label;
  }
  let i = 2;
  while (names.has(`${label} ${i}`)) {
    i += 1;
  }
  return `${label} ${i}`;
}

export function addNode(
  def: PipelineDefinition,
  type: string,
  position: { x: number; y: number },
  container?: string | null,
): { definition: PipelineDefinition; id: string } {
  const spec = componentOf(type);
  if (!spec) {
    throw new Error(`Unknown component ${type}`);
  }
  const id = freshId('n', new Set(def.nodes.map((n) => n.id)));
  const node: PipelineNode = {
    id, type, name: freshName(spec.label, def.nodes), position: { ...position }, config: spec.defaults(),
  };
  const added = { ...def, nodes: [...def.nodes, node] };
  return { definition: container ? setParent(added, id, container) : added, id };
}

export function duplicateNode(def: PipelineDefinition, id: string): { definition: PipelineDefinition; id: string } {
  const node = def.nodes.find((n) => n.id === id);
  if (!node) {
    return { definition: def, id };
  }
  const copyId = freshId('n', new Set(def.nodes.map((n) => n.id)));
  const copy: PipelineNode = {
    ...node,
    id: copyId,
    name: freshName(node.name.replace(/ \d+$/, ''), def.nodes),
    position: { x: node.position.x + 40, y: node.position.y + 40 },
    config: JSON.parse(JSON.stringify(node.config)),
  };
  return { definition: { ...def, nodes: [...def.nodes, copy] }, id: copyId };
}

export function updateNode(def: PipelineDefinition, id: string, patch: Partial<Omit<PipelineNode, 'id'>>): PipelineDefinition {
  return { ...def, nodes: def.nodes.map((n) => (n.id === id ? { ...n, ...patch } : n)) };
}

export function removeNodes(def: PipelineDefinition, ids: string[]): PipelineDefinition {
  const gone = new Set(ids);
  // what sat in a removed container stays, where it was on the canvas
  const kept = def.nodes.filter((n) => !gone.has(n.id)).map((n) => {
    if (!n.parent || !gone.has(n.parent)) {
      return n;
    }
    const at = absolutePosition(def, n.id);
    const { parent, ...rest } = n;
    const container = def.nodes.find((c) => c.id === parent);
    return { ...rest, position: at, ...(container?.parent && !gone.has(container.parent) ? { parent: container.parent, position: relativeTo(def, container.parent, at) } : {}) };
  });
  return {
    ...def,
    nodes: kept,
    edges: def.edges.filter((e) => !gone.has(e.from) && !gone.has(e.to)),
  };
}

/** Where `id` is on the canvas, its containers' positions added. */
export function absolutePosition(def: PipelineDefinition, id: string): { x: number; y: number } {
  let x = 0;
  let y = 0;
  let at = def.nodes.find((n) => n.id === id);
  let hops = 0;
  while (at && hops <= def.nodes.length) {
    x += at.position.x;
    y += at.position.y;
    at = at.parent ? def.nodes.find((n) => n.id === at!.parent) : undefined;
    hops += 1;
  }
  return { x, y };
}

function relativeTo(def: PipelineDefinition, container: string, at: { x: number; y: number }) {
  const origin = absolutePosition(def, container);
  return { x: at.x - origin.x, y: at.y - origin.y };
}

/** The containers `id` sits in, nearest first. */
export function containersOf(def: PipelineDefinition, id: string): string[] {
  const out: string[] = [];
  let at = def.nodes.find((n) => n.id === id)?.parent;
  while (at && !out.includes(at)) {
    out.push(at);
    at = def.nodes.find((n) => n.id === at)?.parent;
  }
  return out;
}

/**
 * `id` moved into `container` (or out of any, `null`), staying where it is
 * on the canvas. A container is not put into itself or into one it holds.
 */
export function setParent(def: PipelineDefinition, id: string, container: string | null): PipelineDefinition {
  const node = def.nodes.find((n) => n.id === id);
  if (!node || (node.parent ?? null) === container) {
    return def;
  }
  if (container && (container === id || containersOf(def, container).includes(id))) {
    return def;
  }
  const at = absolutePosition(def, id);
  const { parent, ...rest } = node;
  const moved = container ? { ...rest, parent: container, position: relativeTo(def, container, at) } : { ...rest, position: at };
  // a container comes before what it holds (React Flow draws parents first)
  const others = def.nodes.filter((n) => n.id !== id);
  const nodes = container ? [...others, moved] : [moved, ...others];
  return { ...def, nodes: orderParentsFirst(nodes) };
}

/** Containers before the nodes in them, the order otherwise kept. */
export function orderParentsFirst<T extends { id: string; parent?: string }>(nodes: T[]): T[] {
  const out: T[] = [];
  const placed = new Set<string>();
  const byId = new Map(nodes.map((n) => [n.id, n]));
  const place = (n: T, depth: number) => {
    if (placed.has(n.id) || depth > nodes.length) {
      return;
    }
    const p = n.parent ? byId.get(n.parent) : undefined;
    if (p) {
      place(p, depth + 1);
    }
    placed.add(n.id);
    out.push(n);
  };
  nodes.forEach((n) => place(n, 0));
  return out;
}

export const CONTAINER_SIZE = { width: 420, height: 260 };

/** The size of container `node` on the canvas. */
export function containerSize(node: PipelineNode): { width: number; height: number } {
  const n = (v: unknown, d: number) => (typeof v === 'number' && v >= 120 ? v : d);
  return { width: n(node.config.width, CONTAINER_SIZE.width), height: n(node.config.height, CONTAINER_SIZE.height) };
}

/**
 * The innermost container under the canvas `point`, leaving out `except`
 * and what it holds (a container is not dropped into itself).
 */
export function containerAt(def: PipelineDefinition, point: { x: number; y: number }, except?: string): string | null {
  let best: { id: string; depth: number } | null = null;
  def.nodes.forEach((n) => {
    if (n.type !== CONTAINER || n.id === except || (except && containersOf(def, n.id).includes(except))) {
      return;
    }
    const at = absolutePosition(def, n.id);
    const size = containerSize(n);
    if (point.x >= at.x && point.y >= at.y && point.x <= at.x + size.width && point.y <= at.y + size.height) {
      const depth = containersOf(def, n.id).length;
      if (!best || depth > best.depth) {
        best = { id: n.id, depth };
      }
    }
  });
  return (best as { id: string } | null)?.id ?? null;
}

/** The nodes a link of order to or from `id` stands for: a container with
 *  all it holds, or the node. */
function members(def: PipelineDefinition, id: string): string[] {
  const node = def.nodes.find((n) => n.id === id);
  if (node?.type !== CONTAINER) {
    return [id];
  }
  return [id, ...def.nodes.filter((n) => containersOf(def, n.id).includes(id)).map((n) => n.id)];
}

export function removeEdges(def: PipelineDefinition, ids: string[]): PipelineDefinition {
  const gone = new Set(ids);
  return { ...def, edges: def.edges.filter((e) => !gone.has(e.id)) };
}

export const inputsOf = (node: PipelineNode) => componentOf(node.type)?.inputs(node.config) ?? [];
export const outputsOf = (node: PipelineNode) => componentOf(node.type)?.outputs(node.config) ?? [];

/** Every "a runs before b": the links of rows, and the links of order
 *  spread over what the containers hold. */
function precedences(def: PipelineDefinition): [string, string][] {
  const out: [string, string][] = [];
  def.edges.forEach((e) => {
    if (!isControlLink(e)) {
      out.push([e.from, e.to]);
      return;
    }
    members(def, e.from).forEach((a) => members(def, e.to).forEach((b) => {
      if (a !== b) {
        out.push([a, b]);
      }
    }));
  });
  return out;
}

/** Whether `to` comes after `from` (rows or order). */
function reaches(def: PipelineDefinition, from: string, to: string): boolean {
  const after = precedences(def);
  const seen = new Set<string>();
  const stack = [from];
  while (stack.length) {
    const id = stack.pop()!;
    if (id === to) {
      return true;
    }
    if (!seen.has(id)) {
      seen.add(id);
      after.filter(([a]) => a === id).forEach(([, b]) => stack.push(b));
    }
  }
  return false;
}

export type Link = { from: string; fromPort: string; to: string; toPort: string };

export function connect(def: PipelineDefinition, link: Link): { definition: PipelineDefinition } | { error: string } {
  const from = def.nodes.find((n) => n.id === link.from);
  const to = def.nodes.find((n) => n.id === link.to);
  if (!from || !to) {
    return { error: 'Unknown node' };
  }
  if (from.id === to.id) {
    return { error: 'A node cannot feed itself' };
  }
  if (link.fromPort === DONE_PORT || link.toPort === AFTER_PORT) {
    if (link.fromPort !== DONE_PORT || link.toPort !== AFTER_PORT) {
      return { error: 'Link "done" to "after": it sets what runs first' };
    }
    if (containersOf(def, to.id).includes(from.id) || containersOf(def, from.id).includes(to.id)) {
      return { error: 'A container already runs what it holds' };
    }
    if (def.edges.some((e) => e.from === link.from && e.to === link.to && isControlLink(e))) {
      return { error: 'These are already linked' };
    }
    const tried = { ...def, edges: [...def.edges, { id: '?', ...link }] };
    if (members(tried, to.id).some((b) => members(tried, from.id).some((a) => a !== b && reaches(def, b, a)))) {
      return { error: 'That would make a loop' };
    }
    const edge: PipelineEdge = { id: freshId('e', new Set(def.edges.map((e) => e.id))), ...link };
    return { definition: { ...def, edges: [...def.edges, edge] } };
  }
  if (!outputsOf(from).includes(link.fromPort)) {
    return { error: `${from.name} has no output ${link.fromPort}` };
  }
  if (!inputsOf(to).includes(link.toPort)) {
    return { error: `${to.name} has no input ${link.toPort}` };
  }
  if (def.edges.some((e) => e.from === link.from && e.fromPort === link.fromPort && e.to === link.to && e.toPort === link.toPort)) {
    return { error: 'These ports are already connected' };
  }
  if (reaches(def, to.id, from.id)) {
    return { error: 'That would make a loop' };
  }
  if (!componentOf(to.type)?.multiInput && def.edges.some((e) => e.to === to.id && e.toPort === link.toPort)) {
    return { error: `${to.name} already has an input there` };
  }
  const edge: PipelineEdge = { id: freshId('e', new Set(def.edges.map((e) => e.id))), ...link };
  return { definition: { ...def, edges: [...def.edges, edge] } };
}

/**
 * The link made by dropping a wire on a component's body: from `from`'s
 * `fromPort` into the first input of `to` that takes it (a free one, or one
 * that takes several), or the error of the first input tried.
 */
export function linkToNode(
  def: PipelineDefinition, from: string, fromPort: string, to: string,
): { definition: PipelineDefinition } | { error: string } {
  const target = def.nodes.find((n) => n.id === to);
  if (!target) {
    return { error: 'Unknown node' };
  }
  if (fromPort === DONE_PORT) {
    return connect(def, { from, fromPort, to, toPort: AFTER_PORT });
  }
  const ports = inputsOf(target);
  if (!ports.length) {
    return { error: `${target.name} takes no input` };
  }
  let first: { error: string } | null = null;
  for (const port of ports) {
    const result = connect(def, { from, fromPort, to, toPort: port });
    if ('definition' in result) {
      return result;
    }
    first = first ?? result;
  }
  return first!;
}

/** What feeds `port` of `node`: the node and output of each edge into it. */
export function upstreamOf(def: PipelineDefinition, node: string, port = 'in'): { node: string; port: string }[] {
  return def.edges.filter((e) => e.to === node && e.toPort === port && !isControlLink(e)).map((e) => ({ node: e.from, port: e.fromPort }));
}

/** The nodes in an order where each comes after what feeds it (cycles last). */
export function topologicalOrder(def: PipelineDefinition): PipelineNode[] {
  const indegree = new Map(def.nodes.map((n) => [n.id, 0]));
  def.edges.forEach((e) => indegree.set(e.to, (indegree.get(e.to) ?? 0) + 1));
  const ready = def.nodes.filter((n) => indegree.get(n.id) === 0).map((n) => n.id);
  const order: string[] = [];
  while (ready.length) {
    const id = ready.shift()!;
    order.push(id);
    def.edges.filter((e) => e.from === id).forEach((e) => {
      const left = (indegree.get(e.to) ?? 0) - 1;
      indegree.set(e.to, left);
      if (left === 0) {
        ready.push(e.to);
      }
    });
  }
  const rest = def.nodes.filter((n) => !order.includes(n.id)).map((n) => n.id);
  const byId = new Map(def.nodes.map((n) => [n.id, n]));
  return [...order, ...rest].map((id) => byId.get(id)!);
}

export const LAYOUT_X = 220;
export const LAYOUT_Y = 130;

/** Columns by depth (longest path from a source), rows in topological order. */
export function autoLayout(def: PipelineDefinition): PipelineDefinition {
  const depth = new Map<string, number>();
  topologicalOrder(def).forEach((n) => {
    const parents = def.edges.filter((e) => e.to === n.id).map((e) => depth.get(e.from) ?? 0);
    depth.set(n.id, parents.length ? Math.max(...parents) + 1 : 0);
  });
  const rows = new Map<number, number>();
  const placed = new Map<string, { x: number; y: number }>();
  topologicalOrder(def).forEach((n) => {
    const d = depth.get(n.id) ?? 0;
    const row = rows.get(d) ?? 0;
    rows.set(d, row + 1);
    placed.set(n.id, { x: 40 + d * LAYOUT_X, y: 40 + row * LAYOUT_Y });
  });
  return { ...def, nodes: def.nodes.map((n) => ({ ...n, position: placed.get(n.id) ?? n.position })) };
}

/** The nodes `node` reads from, itself included. */
export function ancestors(def: PipelineDefinition, node: string): Set<string> {
  const seen = new Set<string>();
  const stack = [node];
  while (stack.length) {
    const id = stack.pop()!;
    if (!seen.has(id)) {
      seen.add(id);
      def.edges.filter((e) => e.to === id && !isControlLink(e)).forEach((e) => stack.push(e.from));
    }
  }
  return seen;
}

/**
 * A key for the preview of `node`: what feeds it (types, configs, edges) and
 * the parameters. A change elsewhere keeps the cached preview.
 */
export function previewKey(def: PipelineDefinition, node: string): string {
  const keep = ancestors(def, node);
  return JSON.stringify({
    node,
    nodes: def.nodes.filter((n) => keep.has(n.id)).map((n) => [n.id, n.type, n.config]),
    edges: def.edges.filter((e) => keep.has(e.to)).map((e) => [e.from, e.fromPort, e.to, e.toPort]),
    parameters: def.parameters,
  });
}

/** The value at a dotted path of a config. */
export function getPath(config: Record<string, any>, path: string): any {
  return path.split('.').reduce<any>((v, k) => (v == null ? undefined : v[k]), config);
}

/** A copy of `config` with `value` at the dotted `path`. */
export function setPath(config: Record<string, any>, path: string, value: any): Record<string, any> {
  const [head, ...rest] = path.split('.');
  if (!rest.length) {
    return { ...config, [head]: value };
  }
  const inner = config[head] && typeof config[head] === 'object' ? config[head] : {};
  return { ...config, [head]: setPath(inner, rest.join('.'), value) };
}

const empty = (v: unknown) => v == null || (typeof v === 'string' && !v.trim()) || (Array.isArray(v) && !v.length);

function missing(fields: FieldSpec[], config: Record<string, any>): string[] {
  return fields
    .filter((f) => f.required && (!f.show || f.show(config)) && empty(getPath(config, f.key)))
    .map((f) => f.label);
}

/** What stops the pipeline from running, as far as the editor can tell. */
export function validateDefinition(def: PipelineDefinition): Problem[] {
  const problems: Problem[] = [];
  const sources = def.nodes.filter((n) => isSource(n.type));
  const sinks = def.nodes.filter((n) => isSink(n.type));
  if (!sources.length) {
    problems.push({ message: 'Add a source' });
  }
  if (!sinks.length) {
    problems.push({ message: 'Add a destination' });
  }
  const streamSources = def.nodes.filter((n) => n.type.startsWith('stream.') && isSource(n.type));
  if (def.mode === 'streaming' && def.nodes.length && !streamSources.length) {
    problems.push({ message: 'A streaming pipeline needs a streaming source' });
  }
  def.nodes.forEach((n) => {
    const spec = componentOf(n.type);
    if (!spec) {
      problems.push({ node: n.id, message: `${n.name}: unknown component ${n.type}` });
      return;
    }
    if (def.mode === 'batch' && spec.mode === 'streaming') {
      problems.push({ node: n.id, message: `${n.name} works in streaming pipelines only` });
    }
    spec.inputs(n.config).forEach((port) => {
      if (!def.edges.some((e) => e.to === n.id && e.toPort === port)) {
        const where = port === 'in' ? 'its input' : `its ${port} input`;
        problems.push({ node: n.id, message: `${n.name}: connect ${where}` });
      }
    });
    if (n.parent && def.nodes.find((c) => c.id === n.parent)?.type !== CONTAINER) {
      problems.push({ node: n.id, message: `${n.name}: its container is gone` });
    }
    if (!isSink(n.type) && !isRowless(n.type) && def.nodes.length > 1 && !def.edges.some((e) => e.from === n.id && !isControlLink(e))) {
      problems.push({ node: n.id, message: `${n.name}: its output goes nowhere` });
    }
    missing(spec.fields, n.config).forEach((label) => problems.push({ node: n.id, message: `${n.name}: ${label} is required` }));
  });
  def.edges.forEach((e) => {
    const from = def.nodes.find((n) => n.id === e.from);
    const to = def.nodes.find((n) => n.id === e.to);
    if (isControlLink(e) && from && to && e.fromPort === DONE_PORT) {
      return;
    }
    if (!from || !to || !outputsOf(from).includes(e.fromPort) || !inputsOf(to).includes(e.toPort)) {
      problems.push({ edge: e.id, message: 'A link joins ports that no longer exist' });
    }
  });
  if (def.nodes.some((n) => precedences(def).some(([a, b]) => a === n.id && reaches(def, b, a)))) {
    problems.push({ message: 'The pipeline has a loop' });
  }
  return problems;
}

/** A port name made of `text`: letters, digits and _, not one of `taken`. */
export function portName(text: string, taken: Set<string>, fallback: string): string {
  const base = text.normalize('NFD').replace(/[\u0300-\u036f]/g, '').toLowerCase()
    .replace(/[^a-z0-9_]+/g, '_').replace(/^_+|_+$/g, '').replace(/^(\d)/, '_$1') || fallback;
  let name = base;
  let i = 2;
  while (taken.has(name)) {
    name = `${base}_${i}`;
    i += 1;
  }
  taken.add(name);
  return name;
}

/**
 * The definition of a custom component made of a pipeline: each source in
 * `inputs` becomes a Component input (its rows come from where the component
 * is used) and each destination in `outputs` a Component output, on ports
 * named after them. The rest stays as it is.
 */
export function toComponentDefinition(def: PipelineDefinition, inputs: string[], outputs: string[]): PipelineDefinition {
  const ins = new Set<string>();
  const outs = new Set<string>();
  return {
    ...def,
    mode: 'batch',
    nodes: def.nodes.map((n) => {
      if (inputs.includes(n.id)) {
        return { ...n, type: 'component.input', config: { port: portName(n.name, ins, 'in'), sample: '' } };
      }
      if (outputs.includes(n.id)) {
        return { ...n, type: 'component.output', config: { port: portName(n.name, outs, 'out') } };
      }
      return n;
    }),
  };
}
