// The dialogs of the editor's toolbar: schedule, executions, API, settings,
// the problems of a check and the parameters of a run.

import { useEffect, useMemo, useState } from 'react';
import { Link } from 'react-router-dom';
import { Copy, Plus, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import {
  Tabs, TabsContent, TabsList, TabsTrigger,
} from '@/components/ui/tabs';
import {
  DataTable, EmptyState, Field, FormDialog, notify, SimpleSelect, Spinner,
} from '@/components/kit';

import {
  apiUrl, deleteSchedule, listPipelineRuns, setSchedule,
} from '../api';
import {
  formatCount, formatDuration, formatWhen, runDuration, StatusBadge, TRIGGER_LABELS,
} from '../status';
import type {
  Pipeline, PipelineDefinition, PipelineRun, PipelineSchedule, Problem, ScheduleKind,
} from '../types';
import { COMPONENT_TYPES } from '../catalog';
import { ApiTester } from './ApiTester';

/** The sources whose files a run can be partitioned by. */
const FILE_SOURCES = ['source.storage', 'source.azure'];

const DAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];

/** "Every 15 minutes", "Daily at 02:00", "Mon, Fri at 08:30". */
export function describeSchedule(s: PipelineSchedule | null | undefined): string {
  if (!s) {
    return 'Not scheduled';
  }
  const off = s.enabled ? '' : ' (paused)';
  if (s.kind === 'interval') {
    return `Every ${s.everyMinutes ?? 60} min${off}`;
  }
  if (s.kind === 'weekly') {
    return `${(s.days ?? []).map((d) => DAYS[d]).join(', ') || 'No day'} at ${s.at ?? '00:00'}${off}`;
  }
  return `Daily at ${s.at ?? '00:00'}${off}`;
}

export function ScheduleDialog({
  open, basePath, pipeline, onClose, onSaved,
}: {
  open: boolean;
  basePath: string;
  pipeline: Pipeline | null;
  onClose: () => void;
  onSaved: (pipeline: Pipeline) => void;
}) {
  const timezone = useMemo(() => Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC', []);
  const [draft, setDraft] = useState<PipelineSchedule>({ kind: 'daily', at: '02:00', enabled: true, timezone });
  const [saving, setSaving] = useState(false);
  useEffect(() => {
    if (open) {
      setDraft(pipeline?.schedule ?? {
        kind: 'daily', at: '02:00', everyMinutes: 60, days: [1], enabled: true, timezone,
      });
    }
  }, [open, pipeline, timezone]);
  if (!pipeline) {
    return null;
  }
  const save = async () => {
    setSaving(true);
    try {
      onSaved(await setSchedule(basePath, pipeline.id, { ...draft, timezone: draft.timezone || timezone }));
      notify.success('Schedule saved');
      onClose();
    } catch (e: any) {
      notify.error(e.message);
    } finally {
      setSaving(false);
    }
  };
  const remove = async () => {
    setSaving(true);
    try {
      await deleteSchedule(basePath, pipeline.id);
      onSaved({ ...pipeline, schedule: null });
      notify.success('Schedule removed');
      onClose();
    } catch (e: any) {
      notify.error(e.message);
    } finally {
      setSaving(false);
    }
  };
  return (
    <FormDialog
      open={open}
      title="Schedule"
      description="Scheduled runs run as you, with your access, checked at each run."
      onClose={onClose}
      footer={(
        <>
          {pipeline.schedule ? <Button variant="outline" className="tw:mr-auto tw:text-destructive" onClick={remove} disabled={saving}>Remove schedule</Button> : null}
          <Button variant="outline" onClick={onClose}>Cancel</Button>
          <Button onClick={save} disabled={saving}>{saving ? <Spinner className="tw:text-current" /> : null}Save</Button>
        </>
      )}
    >
      <div className="tw:flex tw:flex-col tw:gap-4" data-testid="pipeline-schedule">
        <Field label="Run">
          <SimpleSelect
            value={draft.kind}
            options={[{ value: 'interval', label: 'Every N minutes' }, { value: 'daily', label: 'Every day' }, { value: 'weekly', label: 'On days of the week' }]}
            onChange={(v) => setDraft({ ...draft, kind: (v ?? 'daily') as ScheduleKind })}
          />
        </Field>
        {draft.kind === 'interval' ? (
          <Field label="Every (minutes)" htmlFor="schedule-every">
            <Input id="schedule-every" type="number" min={1} value={draft.everyMinutes ?? 60} onChange={(e) => setDraft({ ...draft, everyMinutes: Number(e.target.value) || 1 })} />
          </Field>
        ) : (
          <Field label="At" htmlFor="schedule-at">
            <Input id="schedule-at" type="time" value={draft.at ?? '02:00'} onChange={(e) => setDraft({ ...draft, at: e.target.value })} />
          </Field>
        )}
        {draft.kind === 'weekly' ? (
          <div className="tw:flex tw:flex-wrap tw:gap-1" role="group" aria-label="Days">
            {DAYS.map((d, i) => {
              const on = (draft.days ?? []).includes(i);
              return (
                <Button
                  key={d}
                  size="sm"
                  variant={on ? 'default' : 'outline'}
                  aria-pressed={on}
                  onClick={() => setDraft({ ...draft, days: on ? (draft.days ?? []).filter((x) => x !== i) : [...(draft.days ?? []), i].sort() })}
                >
                  {d}
                </Button>
              );
            })}
          </div>
        ) : null}
        <Field label="Time zone" htmlFor="schedule-tz">
          <Input id="schedule-tz" value={draft.timezone ?? timezone} onChange={(e) => setDraft({ ...draft, timezone: e.target.value })} />
        </Field>
        <div className="tw:flex tw:items-center tw:gap-2">
          <Switch id="schedule-enabled" checked={draft.enabled} onCheckedChange={(v) => setDraft({ ...draft, enabled: v })} />
          <Label htmlFor="schedule-enabled" className="tw:font-normal">Enabled</Label>
        </div>
        {pipeline.schedule?.nextRunAt ? <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{`Next run: ${formatWhen(pipeline.schedule.nextRunAt)}`}</p> : null}
      </div>
    </FormDialog>
  );
}

export function RunsTable({ runs, loading }: { runs: PipelineRun[]; loading?: boolean }) {
  return (
    <DataTable<PipelineRun>
      rows={runs}
      rowKey="id"
      loading={loading}
      emptyText="No run yet"
      columns={[
        { key: 'status', title: 'Status', render: (_v, r) => <StatusBadge status={r.status} /> },
        {
          key: 'id',
          title: 'Run',
          render: (_v, r) => <Link to={`/pipelines/runs/${encodeURIComponent(r.id)}`} className="tw:font-mono tw:text-xs">{r.id.slice(-12)}</Link>,
        },
        ...(runs.some((r) => r.pipelineName) ? [{
          key: 'pipeline',
          title: 'Pipeline',
          render: (_v: unknown, r: PipelineRun) => <Link to={`/pipelines/${encodeURIComponent(r.pipelineId)}`}>{r.pipelineName ?? r.pipelineId}</Link>,
        }] : []),
        { key: 'trigger', title: 'Trigger', render: (_v, r) => TRIGGER_LABELS[r.trigger] ?? r.trigger },
        { key: 'runBy', title: 'By', render: (_v, r) => r.runBy ?? '—' },
        { key: 'startedAt', title: 'Started', render: (_v, r) => formatWhen(r.startedAt ?? r.queuedAt) },
        {
          key: 'duration', title: 'Duration', align: 'right', render: (_v, r) => formatDuration(runDuration(r)),
        },
        {
          key: 'rows', title: 'Rows written', align: 'right', render: (_v, r) => formatCount(r.rowsWritten),
        },
      ]}
    />
  );
}

export function ExecutionsDialog({
  open, basePath, pipelineId, onClose, refreshKey,
}: { open: boolean; basePath: string; pipelineId: string; onClose: () => void; refreshKey?: unknown }) {
  const [runs, setRuns] = useState<PipelineRun[] | null>(null);
  const [errorsOnly, setErrorsOnly] = useState(false);
  useEffect(() => {
    if (!open) {
      return undefined;
    }
    let live = true;
    setRuns(null);
    listPipelineRuns(basePath, pipelineId, 100)
      .then((r) => live && setRuns(r))
      .catch((e) => {
        if (live) {
          setRuns([]);
          notify.error(e.message);
        }
      });
    return () => {
      live = false;
    };
  }, [open, basePath, pipelineId, refreshKey]);
  const shown = (runs ?? []).filter((r) => !errorsOnly || r.status === 'failed');
  return (
    <FormDialog open={open} title="Executions" onClose={onClose} className="tw:sm:max-w-4xl" footer={<Button variant="outline" onClick={onClose}>Close</Button>}>
      <div className="tw:flex tw:items-center tw:justify-between tw:gap-2">
        <div className="tw:flex tw:items-center tw:gap-2">
          <Switch id="runs-errors" checked={errorsOnly} onCheckedChange={setErrorsOnly} />
          <Label htmlFor="runs-errors" className="tw:font-normal">Failed only</Label>
        </div>
        <Link to={`/pipelines/monitor?pipeline=${encodeURIComponent(pipelineId)}`} className="tw:text-sm">Open in the monitor</Link>
      </div>
      <RunsTable runs={shown} loading={runs == null} />
    </FormDialog>
  );
}

function CopyBlock({ text, label }: { text: string; label: string }) {
  return (
    <div className="tw:relative">
      <pre className="tw:m-0 tw:overflow-x-auto tw:rounded-md tw:bg-muted tw:p-3 tw:pr-10 tw:font-mono tw:text-xs tw:whitespace-pre" aria-label={label}>{text}</pre>
      <Button
        size="icon-xs"
        variant="ghost"
        className="tw:absolute tw:top-2 tw:right-2"
        aria-label={`Copy ${label}`}
        onClick={() => {
          void navigator.clipboard?.writeText(text);
          notify.success('Copied');
        }}
      >
        <Copy />
      </Button>
    </div>
  );
}

export function apiExamples(basePath: string, pipelineId: string, parameters: { name: string; default: string }[]) {
  const runUrl = apiUrl(basePath, `/v1/pipelines/${pipelineId}/runs`);
  const statusUrl = apiUrl(basePath, '/v1/pipeline-runs/<runId>');
  const params = parameters.length ? `, "params": {${parameters.map((p) => `"${p.name}": "${p.default}"`).join(', ')}}` : '';
  const headers = '-H "Authorization: Bearer $CUBE_TOKEN" \\\n  -H "x-cube-workspace: $CUBE_WORKSPACE"';
  return {
    runUrl,
    statusUrl,
    run: `curl -X POST "${runUrl}" \\\n  ${headers} \\\n  -H "Content-Type: application/json" \\\n  -d '{"wait": false${params}}'`,
    status: `curl "${statusUrl}" \\\n  ${headers}`,
    cancel: `curl -X POST "${apiUrl(basePath, '/v1/pipeline-runs/<runId>/cancel')}" \\\n  ${headers}`,
    exportXml: `curl "${apiUrl(basePath, `/v1/pipelines/${pipelineId}/export?format=xml`)}" \\\n  ${headers} -o pipeline.xml`,
  };
}

export function ApiDialog({
  open, basePath, pipelineId, definition, onClose,
}: { open: boolean; basePath: string; pipelineId: string; definition: PipelineDefinition; onClose: () => void }) {
  const ex = apiExamples(basePath, pipelineId, definition.parameters);
  return (
    <FormDialog
      open={open}
      title="API"
      description="Run this pipeline from anywhere with its id, then follow the run by its id. Try each call here first."
      onClose={onClose}
      className="tw:w-[min(1100px,96vw)] tw:max-w-none tw:sm:max-w-none"
      footer={<Button variant="outline" onClick={onClose}>Close</Button>}
    >
      <div className="tw:flex tw:min-w-0 tw:flex-col tw:gap-3 tw:text-sm" data-testid="pipeline-api">
        <Field label="Pipeline id"><CopyBlock text={pipelineId} label="pipeline id" /></Field>
        <Tabs defaultValue="try">
          <TabsList>
            <TabsTrigger value="try">Try it</TabsTrigger>
            <TabsTrigger value="curl">curl</TabsTrigger>
          </TabsList>
          <TabsContent value="try" className="tw:pt-3">
            <ApiTester basePath={basePath} pipelineId={pipelineId} definition={definition} />
          </TabsContent>
          <TabsContent value="curl" className="tw:pt-3">
            <div className="tw:grid tw:gap-3 tw:lg:grid-cols-2">
              <Field label="Run (answers 202 with runId and statusUrl)"><CopyBlock text={ex.run} label="run command" /></Field>
              <Field label="Status of a run (status, rows, per-component metrics, logs)"><CopyBlock text={ex.status} label="status command" /></Field>
              <Field label="Cancel a run"><CopyBlock text={ex.cancel} label="cancel command" /></Field>
              <Field label="Export as XML"><CopyBlock text={ex.exportXml} label="export command" /></Field>
            </div>
          </TabsContent>
        </Tabs>
        <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">
          From outside, use an API token of an account with Execute on the workspace. Every endpoint is listed in
          {' '}
          <Link to="/api">APIs</Link>
          .
        </p>
      </div>
    </FormDialog>
  );
}

export function SettingsDialog({
  open, definition, description, onClose, onApply,
}: {
  open: boolean;
  definition: PipelineDefinition;
  description: string;
  onClose: () => void;
  onApply: (definition: PipelineDefinition, description: string) => void;
}) {
  const [draft, setDraft] = useState(definition);
  const [text, setText] = useState(description);
  useEffect(() => {
    if (open) {
      setDraft(definition);
      setText(description);
    }
  }, [open, definition, description]);
  const num = (v: string) => (v === '' ? 0 : Number(v));
  return (
    <FormDialog open={open} title="Pipeline settings" onClose={onClose} okText="Apply" onOk={() => { onApply(draft, text); onClose(); }} className="tw:sm:max-w-xl">
      <Tabs defaultValue="general">
        <TabsList>
          <TabsTrigger value="general">General</TabsTrigger>
          <TabsTrigger value="engine">Engine</TabsTrigger>
          <TabsTrigger value="partitions">Partitions</TabsTrigger>
          <TabsTrigger value="streaming">Streaming</TabsTrigger>
          <TabsTrigger value="parameters">Parameters</TabsTrigger>
        </TabsList>
        <TabsContent value="general" className="tw:flex tw:flex-col tw:gap-4 tw:pt-3">
          <Field label="Description" htmlFor="pipeline-description">
            <Textarea id="pipeline-description" value={text} onChange={(e) => setText(e.target.value)} />
          </Field>
        </TabsContent>
        <TabsContent value="engine" className="tw:grid tw:grid-cols-2 tw:gap-4 tw:pt-3">
          <Field label="Threads (0: all cores)" htmlFor="s-threads">
            <Input id="s-threads" type="number" min={0} value={draft.settings.threads} onChange={(e) => setDraft({ ...draft, settings: { ...draft.settings, threads: num(e.target.value) } })} />
          </Field>
          <Field label="Memory limit, MB (0: default)" htmlFor="s-memory">
            <Input id="s-memory" type="number" min={0} value={draft.settings.memoryLimitMb} onChange={(e) => setDraft({ ...draft, settings: { ...draft.settings, memoryLimitMb: num(e.target.value) } })} />
          </Field>
          <Field label="Timeout (seconds)" htmlFor="s-timeout">
            <Input id="s-timeout" type="number" min={1} value={draft.settings.timeoutSeconds} onChange={(e) => setDraft({ ...draft, settings: { ...draft.settings, timeoutSeconds: num(e.target.value) } })} />
          </Field>
          <Field label="Rows read per source, at most" htmlFor="s-max">
            <Input id="s-max" type="number" min={1} value={draft.settings.maxSourceRows} onChange={(e) => setDraft({ ...draft, settings: { ...draft.settings, maxSourceRows: num(e.target.value) } })} />
          </Field>
          <Field label="Metrics" className="tw:col-span-2">
            <SimpleSelect
              value={draft.settings.metrics}
              options={[
                { value: 'fast', label: 'Fast: rows counted at sources and destinations' },
                { value: 'detailed', label: 'Detailed: rows counted at every component (slower)' },
              ]}
              onChange={(v) => setDraft({ ...draft, settings: { ...draft.settings, metrics: (v ?? 'fast') as 'fast' | 'detailed' } })}
            />
          </Field>
        </TabsContent>
        <TabsContent value="partitions" className="tw:grid tw:grid-cols-2 tw:gap-4 tw:pt-3">
          <p className="tw:col-span-2 tw:m-0 tw:text-xs tw:text-muted-foreground">
            Runs the whole pipeline once per group of files of one source, on a database of its own, several groups at the same time:
            reading, transforming and writing overlap, and memory stays the size of a group. The first group runs alone and prepares the
            destinations; each group writes its own files (name-p00001…).
          </p>
          <Field label="Partition by the files of" className="tw:col-span-2">
            <SimpleSelect
              id="s-partition-source"
              value={draft.settings.partition?.source ?? ''}
              options={[
                { value: '', label: 'No partitions: one run reads every file' },
                ...draft.nodes
                  .filter((n) => FILE_SOURCES.includes(n.type))
                  .map((n) => ({ value: n.id, label: n.name || COMPONENT_TYPES[n.type]?.label || n.id })),
              ]}
              onChange={(v) => setDraft({
                ...draft,
                settings: {
                  ...draft.settings,
                  partition: v ? { filesPerPartition: 1, parallel: 4, ...draft.settings.partition, source: v } : undefined,
                },
              })}
            />
          </Field>
          {draft.settings.partition ? (
            <>
              <Field label="Files per partition" htmlFor="s-partition-files">
                <Input
                  id="s-partition-files"
                  type="number"
                  min={1}
                  value={draft.settings.partition.filesPerPartition}
                  onChange={(e) => setDraft({ ...draft, settings: { ...draft.settings, partition: { ...draft.settings.partition!, filesPerPartition: Math.max(1, num(e.target.value)) } } })}
                />
              </Field>
              <Field label="Partitions at the same time" htmlFor="s-partition-parallel">
                <Input
                  id="s-partition-parallel"
                  type="number"
                  min={1}
                  max={64}
                  value={draft.settings.partition.parallel}
                  onChange={(e) => setDraft({ ...draft, settings: { ...draft.settings, partition: { ...draft.settings.partition!, parallel: Math.min(64, Math.max(1, num(e.target.value))) } } })}
                />
              </Field>
              <p className="tw:col-span-2 tw:m-0 tw:text-xs tw:text-muted-foreground">
                The threads and memory of the Engine tab are shared by the partitions that run at the same time.
              </p>
            </>
          ) : null}
        </TabsContent>
        <TabsContent value="streaming" className="tw:grid tw:grid-cols-2 tw:gap-4 tw:pt-3">
          <Field label="Window (seconds)" htmlFor="st-window">
            <Input id="st-window" type="number" min={1} value={draft.streaming.windowSeconds} onChange={(e) => setDraft({ ...draft, streaming: { ...draft.streaming, windowSeconds: num(e.target.value) || 1 } })} />
          </Field>
          <Field label="Stop after, minutes (0: never)" htmlFor="st-max">
            <Input id="st-max" type="number" min={0} value={draft.streaming.maxRuntimeMinutes} onChange={(e) => setDraft({ ...draft, streaming: { ...draft.streaming, maxRuntimeMinutes: num(e.target.value) } })} />
          </Field>
          <Field label="Events kept per window, at most" htmlFor="st-buffer" className="tw:col-span-2">
            <Input id="st-buffer" type="number" min={1} value={draft.streaming.maxBufferedEvents} onChange={(e) => setDraft({ ...draft, streaming: { ...draft.streaming, maxBufferedEvents: num(e.target.value) } })} />
          </Field>
        </TabsContent>
        <TabsContent value="parameters" className="tw:flex tw:flex-col tw:gap-2 tw:pt-3">
          <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">Write ${'{name}'} in any field; a run gives the value (or the default).</p>
          {draft.parameters.map((p, i) => (
            // eslint-disable-next-line react/no-array-index-key
            <div key={i} className="tw:flex tw:items-center tw:gap-2">
              <Input aria-label="Parameter name" placeholder="name" value={p.name} onChange={(e) => setDraft({ ...draft, parameters: draft.parameters.map((x, j) => (j === i ? { ...x, name: e.target.value.replace(/[^\w]/g, '') } : x)) })} />
              <Input aria-label="Default value" placeholder="default" value={p.default} onChange={(e) => setDraft({ ...draft, parameters: draft.parameters.map((x, j) => (j === i ? { ...x, default: e.target.value } : x)) })} />
              <Button size="icon-sm" variant="ghost" aria-label="Remove parameter" onClick={() => setDraft({ ...draft, parameters: draft.parameters.filter((_, j) => j !== i) })}><X /></Button>
            </div>
          ))}
          <Button size="sm" variant="outline" className="tw:self-start" onClick={() => setDraft({ ...draft, parameters: [...draft.parameters, { name: '', default: '' }] })}>
            <Plus />
            Add parameter
          </Button>
        </TabsContent>
      </Tabs>
    </FormDialog>
  );
}

export function ProblemsDialog({
  open, problems, onClose, onSelect,
}: { open: boolean; problems: Problem[] | null; onClose: () => void; onSelect: (node: string) => void }) {
  return (
    <FormDialog open={open} title="Check" onClose={onClose} footer={<Button variant="outline" onClick={onClose}>Close</Button>}>
      {problems && !problems.length ? <EmptyState>Everything is in place: the pipeline is ready to run.</EmptyState> : null}
      <ul className="tw:m-0 tw:list-none tw:space-y-1 tw:p-0" data-testid="pipeline-problems">
        {(problems ?? []).map((p, i) => (
          // eslint-disable-next-line react/no-array-index-key
          <li key={i}>
            {p.node ? (
              <button type="button" className="tw:cursor-pointer tw:bg-transparent tw:text-left tw:text-sm tw:text-destructive tw:underline-offset-2 tw:hover:underline" onClick={() => { onSelect(p.node!); onClose(); }}>
                {p.message}
              </button>
            ) : <span className="tw:text-sm tw:text-destructive">{p.message}</span>}
          </li>
        ))}
      </ul>
    </FormDialog>
  );
}

export function RunParamsDialog({
  open, parameters, onClose, onRun,
}: { open: boolean; parameters: { name: string; default: string }[]; onClose: () => void; onRun: (params: Record<string, string>) => void }) {
  const [values, setValues] = useState<Record<string, string>>({});
  useEffect(() => {
    if (open) {
      setValues(Object.fromEntries(parameters.map((p) => [p.name, p.default])));
    }
  }, [open, parameters]);
  return (
    <FormDialog open={open} title="Run with" okText="Run" onClose={onClose} onOk={() => { onRun(values); onClose(); }}>
      <div className="tw:flex tw:flex-col tw:gap-3">
        {parameters.map((p) => (
          <Field key={p.name} label={p.name} htmlFor={`param-${p.name}`}>
            <Input id={`param-${p.name}`} value={values[p.name] ?? ''} onChange={(e) => setValues({ ...values, [p.name]: e.target.value })} />
          </Field>
        ))}
      </div>
    </FormDialog>
  );
}
