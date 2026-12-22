// A component on the canvas: an icon tile in its category's colour, the name
// under it, a one-line summary, and, once it ran, its status and rows. One
// handle per port: inputs on the left, outputs on the right, named when there
// is more than one or when the name says something (join, split).

import { memo } from 'react';
import { Handle, NodeResizer, Position } from '@xyflow/react';
import type { Node, NodeProps } from '@xyflow/react';

import { cn } from '@/lib/utils';

import {
  AFTER_PORT, categoryColor, componentOf, DONE_PORT, isRowless,
} from '../catalog';
import { containerSize } from '../graph';
import { formatCount, StatusIcon } from '../status';
import type { NodeRun, PipelineNode } from '../types';

export type PipelineNodeData = {
  node: PipelineNode;
  run?: NodeRun | null;
  // A problem of the last check, shown as a red ring.
  problem?: string | null;
  readOnly?: boolean;
};

export type PipelineFlowNode = Node<PipelineNodeData, 'pipeline' | 'container'>;

/**
 * The ports of order: `after` (runs once what is linked to it is done) and
 * `done` (what is linked from it runs after). On the top and bottom of a
 * component with rows, on the sides of a container or notification.
 */
function OrderHandles({ sides }: { sides: boolean }) {
  return (
    <>
      <Handle
        id={AFTER_PORT}
        type="target"
        position={sides ? Position.Left : Position.Top}
        className="pipeline-handle pipeline-handle-order"
        title="Runs after what is linked here"
      />
      <Handle
        id={DONE_PORT}
        type="source"
        position={sides ? Position.Right : Position.Bottom}
        className="pipeline-handle pipeline-handle-order"
        title="Link to what runs once this is done"
      />
    </>
  );
}

const TILE = 44;

function portTop(i: number, n: number) {
  return n <= 1 ? TILE / 2 : 8 + (i * (TILE - 16)) / (n - 1);
}

export const PipelineNodeView = memo(({ data, selected }: NodeProps<PipelineFlowNode>) => {
  const { node, run, problem } = data;
  const spec = componentOf(node.type);
  const Icon = spec?.icon;
  const color = spec ? categoryColor(spec.category) : 'var(--border)';
  const inputs = spec?.inputs(node.config) ?? [];
  const outputs = spec?.outputs(node.config) ?? [];
  const named = (ports: string[]) => ports.length > 1 || ports.some((p) => p !== 'in' && p !== 'out');
  const rows = run?.events ?? run?.rows;

  return (
    <div
      className="tw:flex tw:w-40 tw:flex-col tw:items-center tw:gap-1 tw:text-center"
      data-testid={`pipeline-node-${node.id}`}
      title={problem ?? spec?.description}
    >
      <div className="tw:relative" style={{ width: TILE, height: TILE }}>
        <OrderHandles sides={!!spec && isRowless(node.type)} />
        {inputs.map((port, i) => (
          <Handle
            key={`in-${port}`}
            id={port}
            type="target"
            position={Position.Left}
            className="pipeline-handle"
            style={{ top: portTop(i, inputs.length), background: 'var(--background)', borderColor: color }}
          >
            {named(inputs) ? (
              <span className="tw:pointer-events-none tw:absolute tw:right-3 tw:-top-2 tw:text-[10px] tw:text-muted-foreground">{port}</span>
            ) : null}
          </Handle>
        ))}
        <div
          className={cn(
            'tw:flex tw:size-full tw:items-center tw:justify-center tw:rounded-xl tw:border-2 tw:bg-card tw:shadow-xs tw:transition-shadow',
            selected ? 'tw:ring-2 tw:ring-ring' : null,
            problem ? 'tw:ring-2 tw:ring-destructive' : null,
          )}
          style={{ borderColor: color }}
        >
          {Icon ? <Icon className="tw:size-5" style={{ color }} /> : null}
          {run ? (
            <span className="tw:absolute tw:-top-2 tw:-right-2 tw:rounded-full tw:bg-background">
              <StatusIcon status={run.status} />
            </span>
          ) : null}
        </div>
        {outputs.map((port, i) => (
          <Handle
            key={`out-${port}`}
            id={port}
            type="source"
            position={Position.Right}
            className="pipeline-handle"
            style={{ top: portTop(i, outputs.length), background: 'var(--background)', borderColor: color }}
          >
            {named(outputs) ? (
              <span className="tw:pointer-events-none tw:absolute tw:left-3 tw:-top-2 tw:whitespace-nowrap tw:text-[10px] tw:text-muted-foreground">{port}</span>
            ) : null}
          </Handle>
        ))}
      </div>
      <span className="tw:max-w-40 tw:truncate tw:text-sm tw:font-medium tw:text-foreground">{node.name}</span>
      <span className="tw:max-w-40 tw:truncate tw:text-[11px] tw:leading-tight tw:text-muted-foreground">
        {spec ? spec.summary(node.config) : node.type}
      </span>
      {run && (rows != null || run.durationMs != null) ? (
        <span className="tw:rounded-full tw:bg-muted tw:px-2 tw:text-[11px] tw:tabular-nums tw:text-muted-foreground" data-testid={`pipeline-node-rows-${node.id}`}>
          {rows != null ? `${formatCount(rows)} ${run.events != null ? 'events' : 'rows'}` : null}
          {rows != null && run.durationMs != null ? ' · ' : null}
          {run.durationMs != null ? `${(run.durationMs / 1000).toFixed(1)} s` : null}
        </span>
      ) : null}
    </div>
  );
});

PipelineNodeView.displayName = 'PipelineNodeView';

/** A container: a framed area that holds components; they run as one step. */
export const ContainerNodeView = memo(({ data, selected }: NodeProps<PipelineFlowNode>) => {
  const { node, run, problem, readOnly } = data;
  const spec = componentOf(node.type);
  const Icon = spec?.icon;
  const size = containerSize(node);
  return (
    <div
      className={cn(
        'pipeline-container tw:relative tw:rounded-xl tw:border-2 tw:border-dashed',
        selected ? 'tw:ring-2 tw:ring-ring' : null,
        problem ? 'tw:ring-2 tw:ring-destructive' : null,
      )}
      style={{ width: '100%', height: '100%', minWidth: 160, minHeight: 120 }}
      data-testid={`pipeline-node-${node.id}`}
      title={problem ?? spec?.description}
    >
      <NodeResizer
        isVisible={!!selected && !readOnly}
        minWidth={160}
        minHeight={120}
        lineClassName="pipeline-container-resize"
        handleClassName="pipeline-container-resize-handle"
      />
      <OrderHandles sides />
      <div className="pipeline-container-header tw:flex tw:items-center tw:gap-1.5 tw:px-2.5 tw:py-1.5 tw:text-xs tw:font-medium tw:text-foreground">
        {Icon ? <Icon className="tw:size-3.5 tw:text-muted-foreground" /> : null}
        <span className="tw:truncate">{node.name}</span>
        {run ? <StatusIcon status={run.status} /> : null}
        <span className="tw:ml-auto tw:text-[10px] tw:text-muted-foreground">{Math.round(size.width)}×{Math.round(size.height)}</span>
      </div>
    </div>
  );
});

ContainerNodeView.displayName = 'ContainerNodeView';

export const NODE_TYPES = { pipeline: PipelineNodeView, container: ContainerNodeView };
