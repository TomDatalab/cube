// "Save as component": the pipeline becomes a custom component of the
// workspace. The sources picked become its inputs (it reads what flows into
// it where it is used) and the destinations picked its outputs; it then shows
// in the palette, under My components, as one node.

import { useEffect, useMemo, useState } from 'react';

import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Textarea } from '@/components/ui/textarea';
import { FormDialog } from '@/components/kit';

import { isSink, isSource } from '../catalog';
import { toComponentDefinition } from '../graph';
import type { PipelineDefinition } from '../types';

export type ComponentDraft = { name: string; description: string; definition: PipelineDefinition };

export function SaveAsComponentDialog({
  open, name, description, definition, onClose, onSave,
}: {
  open: boolean;
  name: string;
  description: string;
  definition: PipelineDefinition;
  onClose: () => void;
  onSave: (draft: ComponentDraft) => Promise<void> | void;
}) {
  const sources = useMemo(() => definition.nodes.filter((n) => isSource(n.type) && !n.type.startsWith('component.')), [definition]);
  const sinks = useMemo(() => definition.nodes.filter((n) => isSink(n.type) && !n.type.startsWith('component.')), [definition]);
  const [title, setTitle] = useState(name);
  const [text, setText] = useState(description);
  const [inputs, setInputs] = useState<string[]>([]);
  const [outputs, setOutputs] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (open) {
      setTitle(name);
      setText(description);
      setInputs([]);
      // its destinations are what it gives back, by default
      setOutputs(sinks.map((n) => n.id));
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps

  const toggle = (list: string[], set: (v: string[]) => void, id: string) => set(list.includes(id) ? list.filter((x) => x !== id) : [...list, id]);
  const empty = !inputs.length && !outputs.length;

  const pick = (label: string, nodes: typeof sources, list: string[], set: (v: string[]) => void, hint: string) => (
    <fieldset className="tw:m-0 tw:flex tw:flex-col tw:gap-1.5 tw:border-0 tw:p-0">
      <legend className="tw:mb-1 tw:text-sm tw:font-medium">{label}</legend>
      <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{hint}</p>
      {nodes.length ? nodes.map((n) => (
        <label key={n.id} className="tw:flex tw:cursor-pointer tw:items-center tw:gap-2 tw:text-sm">
          <Checkbox checked={list.includes(n.id)} onCheckedChange={() => toggle(list, set, n.id)} aria-label={n.name} />
          {n.name}
        </label>
      )) : <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">None in this pipeline.</p>}
    </fieldset>
  );

  return (
    <FormDialog
      open={open}
      title="Save as component"
      description="Make a component of this pipeline, for anyone in the workspace to drop in their pipelines as one step."
      okText="Save component"
      okDisabled={!title.trim() || empty || busy}
      onClose={onClose}
      onOk={async () => {
        setBusy(true);
        try {
          await onSave({ name: title.trim(), description: text.trim(), definition: toComponentDefinition(definition, inputs, outputs) });
        } finally {
          setBusy(false);
        }
      }}
    >
      <div className="tw:flex tw:flex-col tw:gap-4" data-testid="save-as-component">
        <div className="tw:flex tw:flex-col tw:gap-1.5">
          <Label htmlFor="component-name">Name</Label>
          <Input id="component-name" value={title} onChange={(e) => setTitle(e.target.value)} />
        </div>
        <div className="tw:flex tw:flex-col tw:gap-1.5">
          <Label htmlFor="component-description">What it does</Label>
          <Textarea id="component-description" rows={2} value={text} onChange={(e) => setText(e.target.value)} />
        </div>
        {pick('Inputs', sources, inputs, setInputs, 'Sources whose rows come, instead, from what is linked to the component.')}
        {pick('Outputs', sinks, outputs, setOutputs, 'Destinations whose rows go, instead, out of the component.')}
        {empty ? <p className="tw:m-0 tw:text-xs tw:text-destructive">Pick at least one input or output.</p> : null}
        <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">
          Its parameters become the component&apos;s settings. The pipeline itself stays as it is.
        </p>
      </div>
    </FormDialog>
  );
}
