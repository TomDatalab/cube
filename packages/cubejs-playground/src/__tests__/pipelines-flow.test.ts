import { describe, expect, it } from 'vitest';

import {
  componentOf, isSink, isSource, paletteFor, SECRET_MASK, setCustomComponents,
} from '../pages/Pipelines/catalog';
import {
  absolutePosition, addNode, connect, containerAt, linkToNode, newDefinition, normalizeDefinition, removeNodes, setParent,
  toComponentDefinition, validateDefinition,
} from '../pages/Pipelines/graph';
import { stageLoads } from '../pages/Pipelines/status';
import type { PipelineDefinition } from '../pages/Pipelines/types';

const ok = (r: { definition: PipelineDefinition } | { error: string }) => {
  if ('error' in r) {
    throw new Error(r.error);
  }
  return r.definition;
};

/** A container at (100, 100) holding a source and a destination linked. */
function boxed() {
  let def = newDefinition();
  const box = addNode(def, 'control.container', { x: 100, y: 100 });
  def = box.definition;
  const src = addNode(def, 'source.inline', { x: 140, y: 160 }, box.id);
  def = src.definition;
  const out = addNode(def, 'sink.storage', { x: 300, y: 160 }, box.id);
  def = out.definition;
  def = ok(connect(def, { from: src.id, fromPort: 'out', to: out.id, toPort: 'in' }));
  def = { ...def, nodes: def.nodes.map((n) => (n.id === out.id ? { ...n, config: { ...n.config, folder: 'x' } } : n)) };
  return { def, box: box.id, src: src.id, out: out.id };
}

describe('containers', () => {
  it('holds what is dropped in it, positioned inside it', () => {
    const { def, box, src } = boxed();
    const node = def.nodes.find((n) => n.id === src)!;
    expect(node.parent).toBe(box);
    expect(node.position).toEqual({ x: 40, y: 60 });
    expect(absolutePosition(def, src)).toEqual({ x: 140, y: 160 });
    // a container comes before what it holds
    expect(def.nodes.findIndex((n) => n.id === box)).toBeLessThan(def.nodes.findIndex((n) => n.id === src));
  });

  it('finds the innermost container under a point, never the one dragged', () => {
    const { def, box } = boxed();
    expect(containerAt(def, { x: 150, y: 150 })).toBe(box);
    expect(containerAt(def, { x: 50, y: 50 })).toBeNull();
    expect(containerAt(def, { x: 150, y: 150 }, box)).toBeNull();
    const inner = addNode(def, 'control.container', { x: 120, y: 120 }, box);
    expect(containerAt(inner.definition, { x: 130, y: 130 })).toBe(inner.id);
    // a container is not put in one it holds
    expect(setParent(inner.definition, box, inner.id)).toBe(inner.definition);
  });

  it('lets what it held go where it was when moved out or when the container goes', () => {
    const { def, box, src } = boxed();
    const out = setParent(def, src, null);
    expect(out.nodes.find((n) => n.id === src)).toMatchObject({ position: { x: 140, y: 160 } });
    expect(out.nodes.find((n) => n.id === src)!.parent).toBeUndefined();
    const gone = removeNodes(def, [box]);
    expect(gone.nodes.find((n) => n.id === src)).toMatchObject({ position: { x: 140, y: 160 } });
    expect(gone.nodes.find((n) => n.id === src)!.parent).toBeUndefined();
  });

  it('links containers and components in order, not in a loop, not to what it holds', () => {
    let { def } = boxed();
    const first = boxed();
    const box = first.box;
    const b2 = addNode(def, 'control.container', { x: 700, y: 100 });
    def = b2.definition;
    def = ok(connect(def, { from: box, fromPort: 'done', to: b2.id, toPort: 'after' }));
    expect(def.edges.at(-1)).toMatchObject({ from: box, fromPort: 'done', to: b2.id, toPort: 'after' });
    expect(connect(def, { from: b2.id, fromPort: 'done', to: box, toPort: 'after' })).toEqual({ error: 'That would make a loop' });
    expect(connect(def, { from: box, fromPort: 'done', to: first.src, toPort: 'after' })).toEqual({ error: 'A container already runs what it holds' });
    expect(connect(def, { from: box, fromPort: 'out', to: b2.id, toPort: 'after' })).toHaveProperty('error');
    // a wire from "done" dropped on a body links its "after"
    const mail = addNode(def, 'notify.email', { x: 900, y: 100 });
    const linked = ok(linkToNode(mail.definition, b2.id, 'done', mail.id));
    expect(linked.edges.at(-1)).toMatchObject({ to: mail.id, toPort: 'after' });
    // a link of order is no row: the checks pass
    const checked = validateDefinition({
      ...linked,
      nodes: linked.nodes.map((n) => (n.id === mail.id ? { ...n, config: { ...n.config, to: 'ops@example.com' } } : n)),
    });
    expect(checked).toEqual([]);
  });
});

describe('notifications', () => {
  it('neither read nor write rows', () => {
    for (const type of ['notify.email', 'notify.sms', 'notify.teams', 'notify.slack', 'notify.discord', 'notify.telegram', 'notify.webhook']) {
      expect(isSource(type), type).toBe(false);
      expect(isSink(type), type).toBe(false);
    }
    expect(componentOf('notify.email')!.defaults()).toMatchObject({ provider: 'server', when: 'success' });
  });

  it('keep their secrets in password fields', () => {
    const secret = (type: string) => componentOf(type)!.fields.filter((f) => f.kind === 'secret').map((f) => f.key);
    expect(secret('notify.email')).toEqual(['password', 'apiKey']);
    expect(secret('notify.slack')).toEqual(['webhookUrl']);
    expect(secret('notify.sms')).toEqual(['authToken']);
    expect(SECRET_MASK).toBe('••••••••');
  });
});

describe('custom components', () => {
  it('are offered in the palette as one node with their ports and parameters', () => {
    setCustomComponents([{
      id: 'c1', type: 'custom.c1', name: 'Clean orders', description: '', mode: 'batch',
      inputs: ['orders'], outputs: ['clean', 'rejected'], parameters: [{ name: 'min', default: '10' }],
    }]);
    const spec = componentOf('custom.c1')!;
    expect(spec.category).toBe('custom');
    expect(spec.inputs({})).toEqual(['orders']);
    expect(spec.outputs({})).toEqual(['clean', 'rejected']);
    expect(spec.defaults()).toEqual({ params: { min: '10' } });
    expect(paletteFor('batch').map((c) => c.type)).toContain('custom.c1');
    // a component is not offered inside itself; its own ports only in a component
    expect(paletteFor('batch', 'component', 'c1').map((c) => c.type)).not.toContain('custom.c1');
    expect(paletteFor('batch').map((c) => c.type)).not.toContain('component.input');
    expect(paletteFor('batch', 'component').map((c) => c.type)).toContain('component.input');
    setCustomComponents([]);
    expect(componentOf('custom.c1')).toBeUndefined();
  });

  it('are made of a pipeline: the sources picked become inputs, the destinations outputs', () => {
    const { def, src, out } = boxed();
    const c = toComponentDefinition({ ...def, nodes: def.nodes.map((n) => (n.id === src ? { ...n, name: 'Pedidos Brutos' } : n)) }, [src], [out]);
    expect(c.nodes.find((n) => n.id === src)).toMatchObject({ type: 'component.input', config: { port: 'pedidos_brutos' } });
    expect(c.nodes.find((n) => n.id === out)).toMatchObject({ type: 'component.output', config: { port: 'write_file' } });
    expect(c.edges).toEqual(def.edges);
  });
});

describe('partitions and stages', () => {
  it('reads an Azure Storage container with the file fields of the Storage source', () => {
    const azure = componentOf('source.azure')!;
    expect(isSource('source.azure')).toBe(true);
    expect(azure.fields.map((f) => f.key)).toEqual(expect.arrayContaining(['connection', 'container', 'prefix', 'pattern', 'format', 'options.dataset']));
    expect(azure.summary({ ...azure.defaults(), container: 'raw', prefix: 'das/', pattern: '*.h5', format: 'h5' })).toBe('raw/das/*.h5 · h5');
  });

  it('counts a stage busy over the run times the partitions running at once', () => {
    const loads = stageLoads({
      stages: { readMs: 8000, transformMs: 2000, writeMs: 1000 },
      partitions: { total: 10, done: 10, failed: 0, running: 0, parallel: 4, files: 10, bytes: 1 },
    }, 2500);
    expect(loads.map((l) => [l.stage, l.busy])).toEqual([['read', 80], ['transform', 20], ['write', 10]]);
    expect(stageLoads({ stages: { readMs: 500, transformMs: 0, writeMs: 0 } }, 1000)[0].busy).toBe(50);
    expect(stageLoads(null, 1000)).toEqual([]);
  });
});

describe('definitions written through the API', () => {
  it('gives each edge without an id one of its own, so the canvas draws every link', () => {
    const d = normalizeDefinition({
      nodes: [],
      edges: [
        { from: 'a', to: 'b' } as never,
        { from: 'b', to: 'c' } as never,
        { id: 'x', from: 'c', fromPort: 'out', to: 'd', toPort: 'in' },
        { id: 'x', from: 'd', fromPort: 'out', to: 'e', toPort: 'in' },
      ],
    });
    const ids = d.edges.map((e) => e.id);
    expect(new Set(ids).size).toBe(4);
    expect(ids[0]).toBe('e_a_out_b_in');
    expect(ids[2]).toBe('x');
  });
});
