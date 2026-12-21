// The pipelines of the workspace: their mode, their last runs and schedule,
// and what can be done with them (run, edit, duplicate, export, delete), plus
// a new pipeline (blank or from a template) and an import of an XML export.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Link, useHistory } from 'react-router-dom';
import {
  Activity, Copy, Download, Ellipsis, FileUp, Pencil, Play, Plus, Trash, Workflow, Puzzle,
} from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Badge } from '@/components/ui/badge';
import { Button } from '@/components/ui/button';
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu';
import { Input } from '@/components/ui/input';
import {
  DataTable, Field, FormDialog, notify, SearchInput,
} from '@/components/kit';
import { cn } from '@/lib/utils';

import { usePlaygroundContext } from '../../hooks/app-context';
import { useWorkspace } from '../../hooks/workspace';
import {
  createPipeline, deletePipeline, downloadText, duplicatePipeline, exportPipeline, importPipeline, listPipelines, readFileText, startRun,
} from './api';
import { describeSchedule } from './editor/dialogs';
import { newDefinition } from './graph';
import { formatWhen, STATUS_LOOK, StatusIcon } from './status';
import { TEMPLATES } from './templates';
import type {
  Pipeline, PipelineDefinition, PipelineKind, PipelineMode,
} from './types';

type Start = { id: string; label: string; description: string; mode: PipelineMode; build: () => PipelineDefinition };

const STARTS: Start[] = [
  {
    id: 'blank-batch', label: 'Blank batch', description: 'An empty canvas for files and databases.', mode: 'batch', build: () => newDefinition('batch'),
  },
  {
    id: 'blank-streaming', label: 'Blank streaming', description: 'An empty canvas for Kafka, WebSocket and polling.', mode: 'streaming', build: () => newDefinition('streaming'),
  },
  ...TEMPLATES,
];

export function LastRuns({ pipeline }: { pipeline: Pipeline }) {
  const runs = [...(pipeline.lastRuns ?? [])].slice(0, 10).reverse();
  if (!runs.length) {
    return <span className="tw:text-xs tw:text-muted-foreground">No run yet</span>;
  }
  return (
    <span className="tw:flex tw:items-center tw:gap-0.5" aria-label="Last runs">
      {runs.map((r) => (
        <Link key={r.id} to={`/pipelines/runs/${encodeURIComponent(r.id)}`} title={`${STATUS_LOOK[r.status].label} · ${formatWhen(r.startedAt)}`}>
          <StatusIcon status={r.status} />
        </Link>
      ))}
    </span>
  );
}

export function ModeBadge({ mode }: { mode: PipelineMode }) {
  return (
    <Badge variant="outline" className="tw:font-normal tw:capitalize" style={{ borderColor: mode === 'streaming' ? 'var(--model-amber)' : 'var(--model-blue)' }}>
      {mode}
    </Badge>
  );
}

function NewPipelineDialog({
  open, onClose, onCreate,
}: { open: boolean; onClose: () => void; onCreate: (name: string, start: Start) => Promise<void> }) {
  const [name, setName] = useState('');
  const [chosen, setChosen] = useState<string>('blank-batch');
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    if (open) {
      setName('');
      setChosen('blank-batch');
    }
  }, [open]);
  const start = STARTS.find((s) => s.id === chosen)!;
  return (
    <FormDialog
      open={open}
      title="New pipeline"
      onClose={onClose}
      okText="Create"
      saving={busy}
      className="tw:sm:max-w-3xl"
      onOk={async () => {
        setBusy(true);
        try {
          await onCreate(name.trim() || start.label, start);
        } finally {
          setBusy(false);
        }
      }}
    >
      <div className="tw:flex tw:flex-col tw:gap-4" data-testid="new-pipeline">
        <Field label="Name" htmlFor="new-pipeline-name">
          <Input id="new-pipeline-name" value={name} placeholder={start.label} onChange={(e) => setName(e.target.value)} autoFocus />
        </Field>
        <div className="tw:grid tw:grid-cols-1 tw:gap-2 tw:sm:grid-cols-3" role="radiogroup" aria-label="Start from">
          {STARTS.map((s) => (
            <button
              key={s.id}
              type="button"
              role="radio"
              aria-checked={chosen === s.id}
              data-start={s.id}
              className={cn(
                'tw:flex tw:cursor-pointer tw:flex-col tw:gap-1 tw:rounded-lg tw:border tw:bg-card tw:p-3 tw:text-left tw:transition-colors tw:hover:bg-accent',
                chosen === s.id ? 'tw:border-primary tw:ring-2 tw:ring-primary/30' : null,
              )}
              onClick={() => setChosen(s.id)}
            >
              <span className="tw:flex tw:items-center tw:justify-between tw:gap-2 tw:text-sm tw:font-medium">
                {s.label}
                <ModeBadge mode={s.mode} />
              </span>
              <span className="tw:text-xs tw:text-muted-foreground">{s.description}</span>
            </button>
          ))}
        </div>
      </div>
    </FormDialog>
  );
}

/** Its inputs and outputs: the ports of its Component input and output nodes. */
function portsOf(p: Pipeline): string {
  const ports = (type: string, fallback: string) => (p.definition?.nodes ?? [])
    .filter((n) => n.type === type).map((n) => String(n.config?.port || fallback));
  const ins = ports('component.input', 'in');
  const outs = ports('component.output', 'out');
  return `${ins.length ? ins.join(', ') : '—'} · ${outs.length ? outs.join(', ') : '—'}`;
}

/** A new component: an input linked to an output, to build between. */
export function componentStarter(): PipelineDefinition {
  const def = newDefinition('batch');
  return {
    ...def,
    nodes: [
      { id: 'n1', type: 'component.input', name: 'Input', position: { x: 40, y: 80 }, config: { port: 'in', sample: 'id,value\n1,a\n2,b' } },
      { id: 'n2', type: 'component.output', name: 'Output', position: { x: 420, y: 80 }, config: { port: 'out' } },
    ],
    edges: [{ id: 'e1', from: 'n1', fromPort: 'out', to: 'n2', toPort: 'in' }],
  };
}

export function PipelinesListPage() {
  const context = usePlaygroundContext();
  const basePath = context?.basePath || '';
  const workspace = useWorkspace();
  const history = useHistory();
  const [kind, setKind] = useState<PipelineKind>('pipeline');
  const components = kind === 'component';
  const [pipelines, setPipelines] = useState<Pipeline[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [creating, setCreating] = useState(false);
  const [deleting, setDeleting] = useState<Pipeline | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);

  const load = useCallback(() => {
    setError(null);
    setPipelines(null);
    listPipelines(basePath, kind)
      .then(setPipelines)
      .catch((e) => {
        setPipelines([]);
        setError(e.message);
      });
  }, [basePath, kind]);

  useEffect(() => {
    load();
  }, [load, workspace]);

  // a component: one input and one output to build between
  const newComponent = async () => {
    try {
      const definition = componentStarter();
      const created = await createPipeline(basePath, {
        name: 'New component', description: '', mode: 'batch', definition, kind: 'component',
      });
      history.push(`/pipelines/${encodeURIComponent(created.id)}`);
    } catch (e: any) {
      notify.error(e.message);
    }
  };

  const shown = useMemo(() => {
    const q = query.trim().toLowerCase();
    return (pipelines ?? []).filter((p) => !q || `${p.name} ${p.description}`.toLowerCase().includes(q));
  }, [pipelines, query]);

  const run = async (p: Pipeline) => {
    try {
      const answer = await startRun(basePath, p.id);
      notify.success(`Run started: ${p.name}`);
      history.push(`/pipelines/runs/${encodeURIComponent(answer.runId)}`);
    } catch (e: any) {
      notify.error(e.message);
    }
  };

  const exportXml = async (p: Pipeline) => {
    try {
      downloadText(await exportPipeline(basePath, p.id, 'xml'), `${p.name.replace(/[^\w.-]+/g, '_')}.xml`);
    } catch (e: any) {
      notify.error(e.message);
    }
  };

  const onImport = async (file: File | undefined) => {
    if (!file) {
      return;
    }
    try {
      const created = await importPipeline(basePath, await readFileText(file));
      notify.success(`Imported ${created.name}`);
      history.push(`/pipelines/${encodeURIComponent(created.id)}`);
    } catch (e: any) {
      notify.error(e.message);
    }
  };

  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-4 tw:overflow-auto tw:p-6 tw:text-foreground" data-testid="pipelines-list">
      <div className="tw:flex tw:flex-wrap tw:items-center tw:justify-between tw:gap-3">
        <div className="tw:flex tw:items-center tw:gap-3">
          <span className="tw:flex tw:size-10 tw:items-center tw:justify-center tw:rounded-xl tw:border tw:bg-card"><Workflow className="tw:size-5" /></span>
          <div>
            <h1 className="tw:m-0 tw:text-3xl tw:font-semibold">Pipelines</h1>
            <p className="tw:m-0 tw:text-sm tw:text-muted-foreground">Ingest, prepare and deliver data, on demand, on a schedule or from the API.</p>
          </div>
        </div>
        <div className="tw:flex tw:items-center tw:gap-2">
          <Button variant="outline" asChild>
            <Link to="/pipelines/monitor">
              <Activity />
              Monitor
            </Link>
          </Button>
          <Button variant="outline" onClick={() => fileInput.current?.click()}>
            <FileUp />
            Import XML
          </Button>
          <Button onClick={() => setCreating(true)} data-testid="new-pipeline-button">
            <Plus />
            New pipeline
          </Button>
          <input
            ref={fileInput}
            type="file"
            accept=".xml,.json,application/xml,application/json,text/xml"
            className="tw:hidden"
            data-testid="pipelines-import-file"
            onChange={(e) => {
              void onImport(e.target.files?.[0]);
              e.target.value = '';
            }}
          />
        </div>
      </div>
      {error ? <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert> : null}
      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-3">
        <div className="tw:flex tw:rounded-md tw:border tw:p-0.5" role="tablist" aria-label="Show">
          {([['pipeline', 'Pipelines'], ['component', 'My components']] as const).map(([k, text]) => (
            <button
              key={k}
              type="button"
              role="tab"
              aria-selected={kind === k}
              data-testid={`pipelines-kind-${k}`}
              className={`tw:cursor-pointer tw:rounded tw:px-3 tw:py-1 tw:text-sm ${kind === k ? 'tw:bg-primary tw:text-primary-foreground' : 'tw:bg-transparent tw:text-muted-foreground tw:hover:text-foreground'}`}
              onClick={() => setKind(k)}
            >
              {text}
            </button>
          ))}
        </div>
        {components ? (
          <Button size="sm" variant="outline" onClick={() => void newComponent()} data-testid="new-component-button">
            <Puzzle />
            New component
          </Button>
        ) : null}
        <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">
          {components ? 'Pipelines saved as components: drop them in a pipeline as one step (palette, My components).' : null}
        </p>
      </div>
      <SearchInput value={query} onChange={setQuery} placeholder={components ? 'Search components' : 'Search pipelines'} />
      <DataTable<Pipeline>
        rows={shown}
        rowKey="id"
        loading={pipelines == null}
        emptyText={components
          ? (pipelines?.length ? 'No component matches' : 'No component yet: open a pipeline, then More → Save as component.')
          : (pipelines?.length ? 'No pipeline matches' : 'No pipeline yet: create one, or import an XML export.')}
        onRowClick={(p) => history.push(`/pipelines/${encodeURIComponent(p.id)}`)}
        columns={[
          {
            key: 'name',
            title: 'Name',
            render: (_v, p) => (
              <div className="tw:min-w-0">
                <Link to={`/pipelines/${encodeURIComponent(p.id)}`} className="tw:font-medium" onClick={(e) => e.stopPropagation()}>{p.name}</Link>
                {p.description ? <p className="tw:m-0 tw:max-w-md tw:truncate tw:text-xs tw:text-muted-foreground">{p.description}</p> : null}
              </div>
            ),
          },
          ...(components ? [
            { key: 'ports', title: 'Inputs · outputs', render: (_v: unknown, p: Pipeline) => <span className="tw:text-xs">{portsOf(p)}</span> },
            { key: 'components', title: 'Components', align: 'right' as const, render: (_v: unknown, p: Pipeline) => p.definition?.nodes?.length ?? 0 },
          ] : [
            { key: 'mode', title: 'Mode', render: (_v: unknown, p: Pipeline) => <ModeBadge mode={p.mode ?? p.definition?.mode ?? 'batch'} /> },
            { key: 'components', title: 'Components', align: 'right' as const, render: (_v: unknown, p: Pipeline) => p.definition?.nodes?.length ?? 0 },
            { key: 'runs', title: 'Last runs', render: (_v: unknown, p: Pipeline) => <LastRuns pipeline={p} /> },
            { key: 'schedule', title: 'Schedule', render: (_v: unknown, p: Pipeline) => <span className="tw:text-xs">{describeSchedule(p.schedule)}</span> },
          ]),
          { key: 'updated', title: 'Updated', render: (_v, p) => <span className="tw:text-xs">{formatWhen(p.updatedAt)}</span> },
          {
            key: 'actions',
            title: '',
            align: 'right',
            render: (_v, p) => (
              // eslint-disable-next-line jsx-a11y/click-events-have-key-events, jsx-a11y/no-static-element-interactions
              <div className="tw:flex tw:justify-end tw:gap-1" onClick={(e) => e.stopPropagation()}>
                {components ? null : <Button size="icon-sm" variant="ghost" aria-label={`Run ${p.name}`} title="Run" onClick={() => void run(p)}><Play /></Button>}
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button size="icon-sm" variant="ghost" aria-label={`More for ${p.name}`}><Ellipsis /></Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuItem onSelect={() => history.push(`/pipelines/${encodeURIComponent(p.id)}`)}>
                      <Pencil />
                      Edit
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={async () => {
                      try {
                        const copy = await duplicatePipeline(basePath, p.id);
                        notify.success(`Duplicated as ${copy.name}`);
                        load();
                      } catch (e: any) {
                        notify.error(e.message);
                      }
                    }}
                    >
                      <Copy />
                      Duplicate
                    </DropdownMenuItem>
                    <DropdownMenuItem onSelect={() => void exportXml(p)}>
                      <Download />
                      Export XML
                    </DropdownMenuItem>
                    <DropdownMenuSeparator />
                    <DropdownMenuItem variant="destructive" onSelect={() => setDeleting(p)}>
                      <Trash />
                      Delete
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            ),
          },
        ]}
      />
      <NewPipelineDialog
        open={creating}
        onClose={() => setCreating(false)}
        onCreate={async (name, start) => {
          try {
            const definition = start.build();
            const created = await createPipeline(basePath, {
              name, description: start.id.startsWith('blank') ? '' : start.description, mode: definition.mode, definition,
            });
            setCreating(false);
            history.push(`/pipelines/${encodeURIComponent(created.id)}`);
          } catch (e: any) {
            notify.error(e.message);
          }
        }}
      />
      <FormDialog
        open={!!deleting}
        title={components ? 'Delete component' : 'Delete pipeline'}
        description={deleting ? (components
          ? `Delete the component "${deleting.name}"? Pipelines that use it must drop it first. This cannot be undone.`
          : `Delete "${deleting.name}" with its runs and schedule? This cannot be undone.`) : undefined}
        okText="Delete"
        onClose={() => setDeleting(null)}
        onOk={async () => {
          const p = deleting;
          setDeleting(null);
          if (!p) {
            return;
          }
          try {
            await deletePipeline(basePath, p.id);
            notify.success(`Deleted ${p.name}`);
            load();
          } catch (e: any) {
            // a component in use: the message names the pipelines that use it
            notify.error(e.message);
          }
        }}
      >
        {null}
      </FormDialog>
    </div>
  );
}

export default PipelinesListPage;
