import { describe, expect, it } from 'vitest';

import {
  COMPONENT_LIST, componentOf, paletteFor,
} from '../pages/Pipelines/catalog';
import {
  addNode, autoLayout, connect, duplicateNode, inputsOf, linkToNode, newDefinition, outputsOf, previewKey, removeEdges,
  removeNodes, upstreamOf, validateDefinition,
} from '../pages/Pipelines/graph';
import { TEMPLATES } from '../pages/Pipelines/templates';

// Every type of the contract (docs/superpowers/specs/2026-12-21-data-pipelines-design.md).
const SPEC_TYPES = [
  'source.connection', 'source.storage', 'source.azure', 'source.http', 'source.inline', 'source.generator',
  'transform.filter', 'transform.select', 'transform.derive', 'transform.convert', 'transform.aggregate',
  'transform.sort', 'transform.distinct', 'transform.join', 'transform.union', 'transform.split',
  'transform.pivot', 'transform.unpivot', 'transform.window', 'transform.fill', 'transform.split_column',
  'transform.flatten', 'transform.limit', 'transform.quality', 'transform.sql',
  'sink.storage', 'sink.connection',
  'stream.kafka', 'stream.websocket', 'stream.http_poll', 'stream.generator', 'stream.window', 'sink.kafka',
  'component.input', 'component.output', 'control.container',
  'notify.email', 'notify.sms', 'notify.teams', 'notify.slack', 'notify.discord', 'notify.telegram', 'notify.webhook',
];

describe('the pipeline components', () => {
  it('has every component of the contract, and nothing else', () => {
    expect(COMPONENT_LIST.map((c) => c.type).sort()).toEqual([...SPEC_TYPES].sort());
  });

  it('gives each one a label, a description, an icon, a form and a summary of its defaults', () => {
    for (const c of COMPONENT_LIST) {
      expect(c.label, c.type).toBeTruthy();
      expect(c.description, c.type).toBeTruthy();
      expect(c.icon, c.type).toBeTruthy();
      expect(c.fields.length, c.type).toBeGreaterThan(0);
      expect(typeof c.summary(c.defaults()), c.type).toBe('string');
    }
  });

  it('names the ports of the contract', () => {
    expect(componentOf('source.storage')!.inputs({})).toEqual([]);
    expect(componentOf('source.storage')!.outputs({})).toEqual(['out']);
    expect(componentOf('transform.join')!.inputs({})).toEqual(['left', 'right']);
    expect(componentOf('transform.union')!.multiInput).toBe(true);
    expect(componentOf('transform.split')!.outputs({ branches: [{ name: 'big' }, { name: 'small' }] }))
      .toEqual(['big', 'small', 'default']);
    expect(componentOf('sink.storage')!.outputs({})).toEqual([]);
    expect(componentOf('sink.connection')!.inputs({})).toEqual(['in']);
  });

  it('offers streaming components in a streaming pipeline only', () => {
    const batch = paletteFor('batch').map((c) => c.type);
    const streaming = paletteFor('streaming').map((c) => c.type);
    expect(batch).not.toContain('stream.kafka');
    expect(batch).not.toContain('stream.window');
    expect(streaming).toContain('stream.kafka');
    expect(streaming).toContain('source.storage');
    expect(streaming).toContain('sink.storage');
  });
});

describe('editing a pipeline', () => {
  const twoNodes = () => {
    let def = newDefinition('batch');
    const a = addNode(def, 'source.inline', { x: 0, y: 0 });
    def = a.definition;
    const b = addNode(def, 'sink.storage', { x: 300, y: 0 });
    return { def: b.definition, source: a.id, sink: b.id };
  };

  it('adds a node with its defaults and a name of its own', () => {
    let def = newDefinition('batch');
    const first = addNode(def, 'transform.filter', { x: 10, y: 20 });
    def = first.definition;
    const second = addNode(def, 'transform.filter', { x: 10, y: 20 });
    const nodes = second.definition.nodes;
    expect(nodes.map((n) => n.name)).toEqual(['Filter', 'Filter 2']);
    expect(new Set(nodes.map((n) => n.id)).size).toBe(2);
    expect(nodes[0].config).toEqual(componentOf('transform.filter')!.defaults());
    expect(nodes[0].position).toEqual({ x: 10, y: 20 });
  });

  it('connects an output to an input, once', () => {
    const { def, source, sink } = twoNodes();
    const linked = connect(def, { from: source, fromPort: 'out', to: sink, toPort: 'in' });
    expect('error' in linked).toBe(false);
    const next = (linked as any).definition;
    expect(next.edges).toHaveLength(1);
    expect(next.edges[0]).toMatchObject({ from: source, fromPort: 'out', to: sink, toPort: 'in' });
    expect(connect(next, { from: source, fromPort: 'out', to: sink, toPort: 'in' })).toEqual({ error: 'These ports are already connected' });
  });

  it('refuses ports that do not exist, a loop and a second edge into a single input', () => {
    let { def, source, sink } = twoNodes();
    expect(connect(def, { from: sink, fromPort: 'out', to: source, toPort: 'in' })).toHaveProperty('error');
    const f = addNode(def, 'transform.filter', { x: 0, y: 0 });
    def = f.definition;
    const g = addNode(def, 'transform.filter', { x: 0, y: 0 });
    def = g.definition;
    def = (connect(def, { from: f.id, fromPort: 'out', to: g.id, toPort: 'in' }) as any).definition;
    expect(connect(def, { from: g.id, fromPort: 'out', to: f.id, toPort: 'in' })).toEqual({ error: 'That would make a loop' });
    expect(connect(def, { from: source, fromPort: 'out', to: g.id, toPort: 'in' })).toEqual({ error: 'Filter 2 already has an input there' });
    expect(connect(def, { from: g.id, fromPort: 'out', to: g.id, toPort: 'in' })).toHaveProperty('error');
    // a union takes many
    const u = addNode(def, 'transform.union', { x: 0, y: 0 });
    def = u.definition;
    def = (connect(def, { from: source, fromPort: 'out', to: u.id, toPort: 'in' }) as any).definition;
    expect(connect(def, { from: g.id, fromPort: 'out', to: u.id, toPort: 'in' })).not.toHaveProperty('error');
    expect(sink).toBeTruthy();
  });

  it('links a wire dropped on a component into its first free input', () => {
    let { def, source } = twoNodes();
    const join = addNode(def, 'transform.join', { x: 0, y: 0 });
    def = join.definition;
    const other = addNode(def, 'source.inline', { x: 0, y: 0 });
    def = other.definition;
    // the first input of the join, then the second
    def = (linkToNode(def, source, 'out', join.id) as any).definition;
    expect(def.edges.at(-1)).toMatchObject({ from: source, to: join.id, toPort: inputsOf(def.nodes.find((n) => n.id === join.id)!)[0] });
    def = (linkToNode(def, other.id, 'out', join.id) as any).definition;
    expect(def.edges.at(-1)).toMatchObject({ from: other.id, to: join.id, toPort: inputsOf(def.nodes.find((n) => n.id === join.id)!)[1] });
    // no free input left: the first input's refusal
    const third = addNode(def, 'source.inline', { x: 0, y: 0 });
    expect(linkToNode(third.definition, third.id, 'out', join.id)).toHaveProperty('error');
    // a source takes no input
    expect(linkToNode(def, join.id, 'out', source)).toEqual({ error: expect.stringContaining('takes no input') });
  });

  it('removes nodes with their edges, and edges alone', () => {
    const { def, source, sink } = twoNodes();
    const linked = (connect(def, { from: source, fromPort: 'out', to: sink, toPort: 'in' }) as any).definition;
    expect(removeNodes(linked, [source]).nodes.map((n) => n.id)).toEqual([sink]);
    expect(removeNodes(linked, [source]).edges).toEqual([]);
    expect(removeEdges(linked, [linked.edges[0].id]).edges).toEqual([]);
  });

  it('duplicates a node beside it, without its edges', () => {
    const { def, source } = twoNodes();
    const copy = duplicateNode(def, source);
    const node = copy.definition.nodes.find((n) => n.id === copy.id)!;
    expect(node.type).toBe('source.inline');
    expect(node.name).toBe('Typed data 2');
    expect(node.position).toEqual({ x: 40, y: 40 });
  });

  it('knows the ports of a node from its config', () => {
    let def = newDefinition('batch');
    const s = addNode(def, 'transform.split', { x: 0, y: 0 });
    def = s.definition;
    const node = def.nodes[0];
    expect(inputsOf(node)).toEqual(['in']);
    expect(outputsOf(node)).toEqual(['matched', 'default']);
  });

  it('finds what feeds a port', () => {
    let { def, source, sink } = twoNodes();
    def = (connect(def, { from: source, fromPort: 'out', to: sink, toPort: 'in' }) as any).definition;
    expect(upstreamOf(def, sink, 'in')).toEqual([{ node: source, port: 'out' }]);
    expect(upstreamOf(def, source, 'in')).toEqual([]);
  });

  it('lays nodes out left to right by depth', () => {
    let { def, source, sink } = twoNodes();
    const f = addNode(def, 'transform.filter', { x: 999, y: 999 });
    def = f.definition;
    def = (connect(def, { from: source, fromPort: 'out', to: f.id, toPort: 'in' }) as any).definition;
    def = (connect(def, { from: f.id, fromPort: 'out', to: sink, toPort: 'in' }) as any).definition;
    const laid = autoLayout(def);
    const x = (id: string) => laid.nodes.find((n) => n.id === id)!.position.x;
    expect(x(source)).toBeLessThan(x(f.id));
    expect(x(f.id)).toBeLessThan(x(sink));
  });

  it('keys a preview by what feeds the node, not by the rest', () => {
    let { def, source, sink } = twoNodes();
    def = (connect(def, { from: source, fromPort: 'out', to: sink, toPort: 'in' }) as any).definition;
    const before = previewKey(def, source);
    const movedSink = { ...def, nodes: def.nodes.map((n) => (n.id === sink ? { ...n, config: { ...n.config, folder: 'x' } } : n)) };
    expect(previewKey(movedSink, source)).toBe(before);
    const changedSource = { ...def, nodes: def.nodes.map((n) => (n.id === source ? { ...n, config: { ...n.config, text: 'a\n1' } } : n)) };
    expect(previewKey(changedSource, source)).not.toBe(before);
  });
});

describe('checking a pipeline before it runs', () => {
  it('asks for a source, a destination and every input connected', () => {
    let def = newDefinition('batch');
    expect(validateDefinition(def).map((p) => p.message)).toContain('Add a source');
    const f = addNode(def, 'transform.filter', { x: 0, y: 0 });
    def = f.definition;
    const messages = validateDefinition(def).map((p) => p.message);
    expect(messages).toContain('Add a source');
    expect(messages).toContain('Add a destination');
    expect(messages).toContain('Filter: connect its input');
  });

  it('asks for the required fields', () => {
    let def = newDefinition('batch');
    def = addNode(def, 'source.storage', { x: 0, y: 0 }).definition;
    expect(validateDefinition(def).map((p) => p.message)).toContain('File: File is required');
  });

  it('needs a stream source in a streaming pipeline and none in a batch one', () => {
    let def = newDefinition('streaming');
    def = addNode(def, 'source.inline', { x: 0, y: 0 }).definition;
    expect(validateDefinition(def).map((p) => p.message)).toContain('A streaming pipeline needs a streaming source');
    let batch = newDefinition('batch');
    batch = addNode(batch, 'stream.kafka', { x: 0, y: 0 }).definition;
    expect(validateDefinition(batch).map((p) => p.message)).toContain('Kafka works in streaming pipelines only');
  });

  it('accepts every template as it comes', () => {
    expect(TEMPLATES.length).toBeGreaterThanOrEqual(6);
    for (const t of TEMPLATES) {
      const def = t.build();
      const problems = validateDefinition(def).filter((p) => !/is required$/.test(p.message));
      expect(problems, t.id).toEqual([]);
    }
  });
});

describe('Azure source headers-only read', () => {
  it('azure source offers a headers-only read', () => {
    const spec = componentOf('source.azure')!;
    const read = spec.fields.find((f) => f.key === 'read');
    expect(read?.kind).toBe('select');
    expect(read && 'options' in read ? read.options?.map((o) => o.value) : []).toEqual(['files', 'headers']);
    expect(spec.defaults().read).toBe('files');
    const format = spec.fields.find((f) => f.key === 'format')!;
    expect(format.show!({ read: 'headers', format: 'auto' })).toBe(false);
    expect(format.show!({ read: 'files', format: 'auto' })).toBe(true);
    const delimiter = spec.fields.find((f) => f.key === 'options.delimiter')!;
    expect(delimiter.show!({ read: 'headers', format: 'csv' })).toBe(false);
    expect(delimiter.show!({ read: 'files', format: 'csv' })).toBe(true);
  });
});

describe('table sink keys', () => {
  it('table sink offers order and partition keys', () => {
    const spec = componentOf('sink.connection')!;
    const order = spec.fields.find((f) => f.key === 'orderBy')!;
    const partition = spec.fields.find((f) => f.key === 'partitionBy')!;
    expect(order.kind).toBe('columns');
    expect(partition.kind).toBe('text');
    expect(order.show!({ mode: 'replace' })).toBe(true);
    expect(order.show!({ mode: 'create' })).toBe(true);
    expect(order.show!({ mode: 'append', createIfMissing: true })).toBe(true);
    expect(order.show!({ mode: 'append' })).toBe(false);
    expect(partition.show!({ mode: 'upsert' })).toBe(false);
  });
});
