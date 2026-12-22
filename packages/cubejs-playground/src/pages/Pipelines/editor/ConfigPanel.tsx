// The right panel: the form of the selected component (its name and every
// field of its spec), the problems the last check found in it, and the
// actions on it. With nothing selected, how to build a pipeline.

import { CopyPlus, MousePointerClick, Trash } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';

import { categoryColor, componentOf } from '../catalog';
import type { PipelineNode, Problem } from '../types';
import { FieldControl } from './FieldControl';

export function ConfigPanel({
  node, problems, onChange, onRename, onDelete, onDuplicate, readOnly,
}: {
  node: PipelineNode | null;
  problems: Problem[];
  onChange: (config: Record<string, any>) => void;
  onRename: (name: string) => void;
  onDelete: () => void;
  onDuplicate: () => void;
  readOnly?: boolean;
}) {
  if (!node) {
    return (
      <div className="tw:flex tw:flex-col tw:gap-3 tw:p-4 tw:text-sm tw:text-muted-foreground" data-testid="pipeline-config-empty">
        <MousePointerClick className="tw:size-6" />
        <p className="tw:m-0 tw:font-medium tw:text-foreground">Build your pipeline</p>
        <ol className="tw:m-0 tw:list-decimal tw:space-y-1 tw:pl-4">
          <li>Drag a source from the left (or click it).</li>
          <li>Add transformations and a destination.</li>
          <li>Link an output (right dot) to an input (left dot).</li>
          <li>Select a component to set it up and preview its rows.</li>
          <li>Save, then Run, Schedule or call it from the API.</li>
        </ol>
      </div>
    );
  }
  const spec = componentOf(node.type);
  if (!spec) {
    return <div className="tw:p-4 tw:text-sm tw:text-destructive">{`Unknown component ${node.type}`}</div>;
  }
  const Icon = spec.icon;
  const mine = problems.filter((p) => p.node === node.id);
  return (
    <div className="tw:flex tw:flex-col tw:gap-4 tw:p-4" data-testid="pipeline-config">
      <div className="tw:flex tw:items-start tw:gap-3">
        <span className="tw:flex tw:size-9 tw:shrink-0 tw:items-center tw:justify-center tw:rounded-lg tw:border-2" style={{ borderColor: categoryColor(spec.category) }}>
          <Icon className="tw:size-4" style={{ color: categoryColor(spec.category) }} />
        </span>
        <div className="tw:min-w-0">
          <p className="tw:m-0 tw:text-sm tw:font-semibold">{spec.label}</p>
          <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{spec.description}</p>
        </div>
      </div>
      <div className="tw:flex tw:flex-col tw:gap-1.5">
        <Label htmlFor="pipeline-node-name">Name</Label>
        <Input id="pipeline-node-name" value={node.name} disabled={readOnly} onChange={(e) => onRename(e.target.value)} />
      </div>
      {mine.length ? (
        <ul className="tw:m-0 tw:list-none tw:space-y-1 tw:rounded-md tw:border tw:border-destructive/50 tw:bg-destructive/5 tw:p-2 tw:text-xs tw:text-destructive" data-testid="pipeline-node-problems">
          {mine.map((p) => <li key={p.message}>{p.message.replace(`${node.name}: `, '')}</li>)}
        </ul>
      ) : null}
      <fieldset disabled={readOnly} className="tw:m-0 tw:flex tw:min-w-0 tw:flex-col tw:gap-4 tw:border-0 tw:p-0">
        {spec.fields.map((f) => <FieldControl key={f.key} field={f} config={node.config} onChange={onChange} />)}
      </fieldset>
      {!readOnly ? (
        <div className="tw:flex tw:gap-2 tw:border-t tw:pt-3">
          <Button size="sm" variant="outline" onClick={onDuplicate}>
            <CopyPlus />
            Duplicate
          </Button>
          <Button size="sm" variant="outline" className="tw:text-destructive" onClick={onDelete}>
            <Trash />
            Delete
          </Button>
        </div>
      ) : null}
    </div>
  );
}
