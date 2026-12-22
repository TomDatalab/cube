// The canvas: the pipeline's components and links in React Flow. Moving a
// component, linking ports and deleting go back to the definition (the one
// source of truth); dropping a component of the palette adds it there.

import '@xyflow/react/dist/style.css';
import '../pipelines.css';

import {
  DragEvent, useCallback, useMemo, useRef, useState,
} from 'react';
import {
  Background, BackgroundVariant, Controls, MiniMap, ReactFlow, useReactFlow,
} from '@xyflow/react';
import type {
  Connection, Edge, EdgeChange, FinalConnectionState, IsValidConnection, NodeChange,
} from '@xyflow/react';

import {
  AFTER_PORT, categoryColor, componentOf, CONTAINER, DONE_PORT, isControlLink,
} from '../catalog';
import {
  absolutePosition, connect, containerAt, containerSize, linkToNode, removeEdges, removeNodes, setParent, updateNode,
} from '../graph';
import type { NodeRun, PipelineDefinition, Problem } from '../types';
import { cn } from '@/lib/utils';

import { DRAG_TYPE } from './Palette';
import { NODE_TYPES, PipelineFlowNode } from './PipelineNodeView';

export const SNAP: [number, number] = [20, 20];

// How near a port (in screen pixels) a dropped wire snaps to it.
export const CONNECTION_RADIUS = 40;

/** The component under the pointer where a wire was dropped, if any. */
export function nodeAtPoint(x: number, y: number): string | null {
  const hit = typeof document.elementsFromPoint === 'function' ? document.elementsFromPoint(x, y) : [];
  for (const el of hit) {
    const node = (el as HTMLElement).closest?.('.react-flow__node') as HTMLElement | null;
    if (node?.dataset.id) {
      return node.dataset.id;
    }
  }
  return null;
}

export function flowNodes(
  def: PipelineDefinition,
  selected: string | null,
  runNodes?: Record<string, NodeRun> | null,
  problems?: Problem[],
  readOnly?: boolean,
  measured?: Record<string, { width: number; height: number }>,
): PipelineFlowNode[] {
  return def.nodes.map((n) => {
    const container = n.type === CONTAINER;
    const size = container ? containerSize(n) : null;
    return {
    id: n.id,
    type: container ? 'container' as const : 'pipeline' as const,
    position: n.position,
    ...(n.parent && def.nodes.some((p) => p.id === n.parent) ? { parentId: n.parent } : {}),
    ...(size ? { width: size.width, height: size.height, style: { width: size.width, height: size.height }, zIndex: -1 } : {}),
    // React Flow keeps a node's handles only while it is given its size back.
    measured: size ?? measured?.[n.id],
    selected: n.id === selected,
    draggable: !readOnly,
    connectable: !readOnly,
    deletable: !readOnly,
    data: {
      node: n,
      run: runNodes?.[n.id] ?? null,
      problem: problems?.find((p) => p.node === n.id)?.message ?? null,
      readOnly,
    },
  };
  });
}

export function flowEdges(def: PipelineDefinition, runNodes?: Record<string, NodeRun> | null): Edge[] {
  return def.edges.map((e) => {
    const status = runNodes?.[e.to]?.status;
    const fromStatus = runNodes?.[e.from]?.status;
    const running = status === 'running' || (fromStatus === 'running');
    return {
      id: e.id,
      source: e.from,
      sourceHandle: e.fromPort,
      target: e.to,
      targetHandle: e.toPort,
      className: cn(
        isControlLink(e) ? 'pipeline-edge-order' : null,
        running ? 'pipeline-edge-running' : status === 'failed' ? 'pipeline-edge-failed' : null,
      ) || undefined,
      label: e.fromPort !== 'out' && !isControlLink(e) ? e.fromPort : undefined,
      labelStyle: { fontSize: 10 },
    };
  });
}

export function PipelineCanvas({
  definition, selected, runNodes, problems, readOnly, onSelect, onChange, onError, onDropComponent,
}: {
  definition: PipelineDefinition;
  selected: string | null;
  runNodes?: Record<string, NodeRun> | null;
  problems?: Problem[];
  readOnly?: boolean;
  onSelect: (id: string | null) => void;
  // `transient`: a drag in progress (no undo step yet).
  onChange?: (next: PipelineDefinition, transient?: boolean) => void;
  onError?: (message: string) => void;
  // `container`: the container it was dropped in (the position is the canvas one).
  onDropComponent?: (type: string, position: { x: number; y: number }, container?: string | null) => void;
}) {
  const flow = useReactFlow();
  // The definition as last changed here: React Flow may report node and
  // edge changes in the same tick (Delete), before the parent renders again.
  const current = useRef(definition);
  current.current = definition;
  const commit = useCallback((next: PipelineDefinition, transient?: boolean) => {
    current.current = next;
    onChange?.(next, transient);
  }, [onChange]);
  const [measured, setMeasured] = useState<Record<string, { width: number; height: number }>>({});
  const nodes = useMemo(
    () => flowNodes(definition, selected, runNodes, problems, readOnly, measured),
    [definition, selected, runNodes, problems, readOnly, measured],
  );
  const edges = useMemo(() => flowEdges(definition, runNodes), [definition, runNodes]);

  const onNodesChange = useCallback((changes: NodeChange<PipelineFlowNode>[]) => {
    const before = current.current;
    let next = before;
    let transient = false;
    let touched = false;
    const sizes: Record<string, { width: number; height: number }> = {};
    changes.forEach((c) => {
      const isContainer = 'id' in c && next.nodes.find((n) => n.id === c.id)?.type === CONTAINER;
      if (c.type === 'dimensions' && c.dimensions && isContainer && c.resizing !== undefined) {
        // a container resized: its size is part of the definition
        const node = next.nodes.find((n) => n.id === c.id)!;
        next = updateNode(next, c.id, { config: { ...node.config, width: Math.round(c.dimensions.width), height: Math.round(c.dimensions.height) } });
        transient = transient || !!c.resizing;
        touched = true;
      } else if (c.type === 'dimensions' && c.dimensions) {
        sizes[c.id] = { width: c.dimensions.width, height: c.dimensions.height };
      } else if (c.type === 'position' && c.position) {
        next = { ...next, nodes: next.nodes.map((n) => (n.id === c.id ? { ...n, position: { x: Math.round(c.position!.x), y: Math.round(c.position!.y) } } : n)) };
        transient = transient || !!c.dragging;
        touched = true;
      } else if (c.type === 'position' && c.dragging === false) {
        // the end of a drag: record it as one step
        touched = true;
      } else if (c.type === 'remove' && !readOnly) {
        next = removeNodes(next, [c.id]);
        touched = true;
        if (c.id === selected) {
          onSelect(null);
        }
      } else if (c.type === 'select') {
        if (c.selected) {
          onSelect(c.id);
        } else if (c.id === selected) {
          onSelect(null);
        }
      }
    });
    if (Object.keys(sizes).length) {
      setMeasured((m) => ({ ...m, ...sizes }));
    }
    if (touched && onChange && !readOnly) {
      commit(next === before ? { ...before } : next, transient);
    }
  }, [commit, onChange, onSelect, readOnly, selected]);

  const onEdgesChange = useCallback((changes: EdgeChange[]) => {
    // a removed node's links went with it (one undo step, not two)
    const gone = changes.filter((c) => c.type === 'remove').map((c) => (c as { id: string }).id)
      .filter((id) => current.current.edges.some((e) => e.id === id));
    if (gone.length && onChange && !readOnly) {
      commit(removeEdges(current.current, gone));
    }
  }, [commit, onChange, readOnly]);

  const onConnect = useCallback((c: Connection) => {
    if (readOnly || !onChange) {
      return;
    }
    const result = connect(current.current, {
      from: c.source, fromPort: c.sourceHandle ?? 'out', to: c.target, toPort: c.targetHandle ?? 'in',
    });
    if ('error' in result) {
      onError?.(result.error);
    } else {
      commit(result.definition);
    }
  }, [commit, onChange, onError, readOnly]);

  // Only links the definition accepts light up while a wire is dragged.
  const isValidConnection = useCallback<IsValidConnection>((c) => 'definition' in connect(current.current, {
    from: c.source, fromPort: c.sourceHandle ?? 'out', to: c.target, toPort: c.targetHandle ?? 'in',
  }), []);

  // A wire dropped on a component's body (not on a port): into its first
  // input that takes it; started from an input, from the component's output.
  const onConnectEnd = useCallback((event: MouseEvent | TouchEvent, state: FinalConnectionState) => {
    if (readOnly || !onChange || state.isValid || !state.fromNode || !state.fromHandle) {
      return;
    }
    const point = 'changedTouches' in event ? event.changedTouches[0] : event;
    const over = point ? nodeAtPoint(point.clientX, point.clientY) : null;
    if (!over || over === state.fromNode.id) {
      return;
    }
    const fromPort = state.fromHandle.id ?? (state.fromHandle.type === 'source' ? 'out' : 'in');
    const def = current.current;
    let result: { definition: PipelineDefinition } | { error: string };
    if (fromPort === AFTER_PORT) {
      result = connect(def, { from: over, fromPort: DONE_PORT, to: state.fromNode.id, toPort: AFTER_PORT });
    } else if (state.fromHandle.type === 'source') {
      result = linkToNode(def, state.fromNode.id, fromPort, over);
    } else {
      const source = def.nodes.find((n) => n.id === over);
      const outs = source ? componentOf(source.type)?.outputs(source.config) ?? [] : [];
      result = outs.length
        ? connect(def, { from: over, fromPort: outs[0], to: state.fromNode.id, toPort: fromPort })
        : { error: `${source?.name ?? 'That component'} has no output` };
    }
    if ('error' in result) {
      onError?.(result.error);
    } else {
      commit(result.definition);
    }
  }, [commit, onChange, onError, readOnly]);

  const onDrop = useCallback((e: DragEvent) => {
    const type = e.dataTransfer.getData(DRAG_TYPE);
    if (!type || !onDropComponent) {
      return;
    }
    e.preventDefault();
    const at = flow.screenToFlowPosition({ x: e.clientX, y: e.clientY });
    const position = { x: Math.round(at.x / SNAP[0]) * SNAP[0] - 60, y: Math.round(at.y / SNAP[1]) * SNAP[1] - 20 };
    // dropped in a container: it goes in it
    onDropComponent(type, position, containerAt(current.current, at));
  }, [flow, onDropComponent]);

  // A component dragged into a container goes in it; dragged out, out of it.
  const onNodeDragStop = useCallback((_e: unknown, dragged: PipelineFlowNode) => {
    if (readOnly || !onChange) {
      return;
    }
    const def = current.current;
    const node = def.nodes.find((n) => n.id === dragged.id);
    if (!node) {
      return;
    }
    const at = absolutePosition(def, node.id);
    const size = node.type === CONTAINER ? containerSize(node) : (dragged.measured ?? { width: 160, height: 80 });
    const center = { x: at.x + (size.width ?? 160) / 2, y: at.y + Math.min(size.height ?? 80, 44) / 2 };
    const into = containerAt(def, center, node.id);
    if ((node.parent ?? null) !== into) {
      commit(setParent(def, node.id, into));
    }
  }, [commit, onChange, readOnly]);

  return (
    <ReactFlow
      nodes={nodes}
      edges={edges}
      nodeTypes={NODE_TYPES}
      onNodesChange={onNodesChange}
      onEdgesChange={onEdgesChange}
      onConnect={onConnect}
      onConnectEnd={onConnectEnd}
      onNodeDragStop={onNodeDragStop}
      isValidConnection={isValidConnection}
      connectionRadius={CONNECTION_RADIUS}
      connectionLineStyle={{ strokeWidth: 2, stroke: 'var(--primary)' }}
      onPaneClick={() => onSelect(null)}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes(DRAG_TYPE)) {
          e.preventDefault();
          e.dataTransfer.dropEffect = 'copy';
        }
      }}
      onDrop={onDrop}
      snapToGrid
      snapGrid={SNAP}
      fitView
      fitViewOptions={{ padding: 0.3, maxZoom: 1.2 }}
      minZoom={0.2}
      maxZoom={2}
      deleteKeyCode={readOnly ? null : ['Delete', 'Backspace']}
      nodesDraggable={!readOnly}
      nodesConnectable={!readOnly}
      proOptions={{ hideAttribution: true }}
      defaultEdgeOptions={{ style: { strokeWidth: 1.5 } }}
    >
      <Background variant={BackgroundVariant.Dots} gap={16} size={1} color="var(--border)" />
      <Controls showInteractive={false} className="pipeline-controls" />
      <MiniMap
        className="pipeline-minimap"
        ariaLabel="Overview of the pipeline"
        pannable
        zoomable
        nodeColor={(n) => {
          const spec = componentOf((n.data as any)?.node?.type ?? '');
          return spec ? categoryColor(spec.category) : 'var(--muted-foreground)';
        }}
        nodeStrokeWidth={0}
        nodeBorderRadius={4}
      />
    </ReactFlow>
  );
}
