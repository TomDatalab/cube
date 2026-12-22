// The pipeline editor: palette, canvas, the form of the selected component
// and the preview of its rows, under a toolbar that saves, checks, runs,
// schedules, exports and imports the pipeline.

import {
  useCallback, useEffect, useMemo, useRef, useState,
} from 'react';
import { useHistory, useParams } from 'react-router-dom';
import { ReactFlowProvider, useReactFlow } from '@xyflow/react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { FormDialog, notify, Spinner } from '@/components/kit';

import { usePlaygroundContext } from '../../hooks/app-context';
import {
  cancelRun, createPipeline, downloadText, getPipeline, listCustomComponents, POLL_MS, getRun, isActive, readFileText,
  savePipeline, startRun, validatePipeline,
} from './api';
import {
  componentOf, isRowless, isSink, setCustomComponents,
} from './catalog';
import {
  addNode, autoLayout, duplicateNode, normalizeDefinition, removeNodes, updateNode, upstreamOf, validateDefinition,
} from './graph';
import type {
  Pipeline, PipelineDefinition, PipelineMode, PipelineRun, Problem,
} from './types';
import { pipelineFromXml, pipelineToXml } from './xml';
import { PipelineCanvas } from './editor/Canvas';
import { SaveAsComponentDialog } from './editor/ComponentDialog';
import { ConfigPanel } from './editor/ConfigPanel';
import { FormSourcesContext } from './editor/FieldControl';
import { Palette } from './editor/Palette';
import { PreviewPanel } from './editor/PreviewPanel';
import { Toolbar } from './editor/Toolbar';
import {
  ApiDialog, describeSchedule, ExecutionsDialog, ProblemsDialog, RunParamsDialog, ScheduleDialog, SettingsDialog,
} from './editor/dialogs';
import { useFormSources } from './editor/useFormSources';
import { useInputColumns, useNodePreview, usePreviewCache } from './editor/usePreview';
import { useUndo } from './editor/useUndo';

type Dialog = 'schedule' | 'executions' | 'api' | 'settings' | 'problems' | 'params' | 'import' | 'component' | null;

const typing = (target: EventTarget | null) => {
  if (!(target instanceof HTMLElement)) {
    return false;
  }
  return target.tagName === 'INPUT' || target.tagName === 'TEXTAREA' || target.isContentEditable || target.getAttribute('role') === 'combobox';
};

/** Dedupe the problems of the editor's check and of the server's. */
function mergeProblems(a: Problem[], b: Problem[]): Problem[] {
  const seen = new Set<string>();
  return [...a, ...b].filter((p) => {
    const key = `${p.node ?? ''}|${p.message}`;
    if (seen.has(key)) {
      return false;
    }
    seen.add(key);
    return true;
  });
}

function Editor({ initial, basePath }: { initial: Pipeline; basePath: string }) {
  const flow = useReactFlow();
  const history = useHistory();
  const canvasRef = useRef<HTMLDivElement>(null);
  const [pipeline, setPipeline] = useState(initial);
  const [name, setName] = useState(initial.name);
  const [description, setDescription] = useState(initial.description ?? '');
  const def = useUndo<PipelineDefinition>(normalizeDefinition(initial.definition));
  const definition = def.value;
  const [saved, setSaved] = useState(() => JSON.stringify({ n: initial.name, d: initial.description ?? '', def: normalizeDefinition(initial.definition) }));
  const dirty = JSON.stringify({ n: name, d: description, def: definition }) !== saved;
  const [saving, setSaving] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  const [problems, setProblems] = useState<Problem[] | null>(null);
  const [validating, setValidating] = useState(false);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [run, setRun] = useState<PipelineRun | null>(null);
  const [starting, setStarting] = useState(false);
  const [previewOpen, setPreviewOpen] = useState(true);
  const [imported, setImported] = useState<{ name: string; definition: PipelineDefinition } | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);

  const kind = initial.kind ?? 'pipeline';
  const [customVersion, setCustomVersion] = useState(0);
  // the workspace's custom components: offered in the palette, drawn on the canvas
  const loadCustom = useCallback(() => listCustomComponents(basePath)
    .then((list) => {
      setCustomComponents(list);
      setCustomVersion((v) => v + 1);
    })
    .catch(() => undefined), [basePath]);
  useEffect(() => {
    void loadCustom();
  }, [loadCustom]);
  const previewOf = useMemo(() => ({ pipeline: initial.id, kind }), [initial.id, kind]);
  const sources = useFormSources(basePath);
  const cache = usePreviewCache(basePath, previewOf);
  const node = definition.nodes.find((n) => n.id === selected) ?? null;
  const rowless = !!node && isRowless(node.type);
  const previewNode = !node || rowless ? null : isSink(node.type) ? (upstreamOf(definition, node.id)[0]?.node ?? null) : node.id;
  const preview = useNodePreview(cache, definition, previewNode, previewOpen);
  const columns = useInputColumns(cache, definition, selected);
  const formSources = useMemo(() => ({ ...sources, columns }), [sources, columns]);

  // leaving with unsaved changes: ask
  useEffect(() => {
    if (!dirty) {
      return undefined;
    }
    const onBeforeUnload = (e: BeforeUnloadEvent) => {
      e.preventDefault();
      e.returnValue = '';
    };
    window.addEventListener('beforeunload', onBeforeUnload);
    const unblock = history.block(() => (window.confirm('Leave without saving the pipeline?') ? undefined : false));
    return () => {
      window.removeEventListener('beforeunload', onBeforeUnload);
      unblock();
    };
  }, [dirty, history]);

  const save = useCallback(async (): Promise<Pipeline | null> => {
    setSaving(true);
    try {
      const next = await savePipeline(basePath, pipeline.id, {
        name: name.trim() || 'Untitled pipeline', description, definition, expectedVersion: pipeline.version,
      });
      setPipeline(next);
      setSaved(JSON.stringify({ n: name, d: description, def: definition }));
      notify.success('Pipeline saved');
      return next;
    } catch (e: any) {
      notify.error(e.status === 409 ? 'Someone saved this pipeline in the meantime: reload it to see their version.' : e.message);
      return null;
    } finally {
      setSaving(false);
    }
  }, [basePath, pipeline, name, description, definition]);

  // follow the active run
  useEffect(() => {
    if (!run || !isActive(run.status)) {
      return undefined;
    }
    const timer = setTimeout(() => {
      getRun(basePath, run.id)
        .then((next) => {
          setRun(next);
          if (!isActive(next.status)) {
            if (next.status === 'succeeded') {
              notify.success(`Run succeeded: ${(next.rowsWritten ?? 0).toLocaleString('en-US')} rows written`);
            } else if (next.status === 'failed') {
              notify.error(`Run failed: ${next.error ?? 'see its logs'}`);
            }
          }
        })
        .catch(() => setRun({ ...run }));
    }, POLL_MS);
    return () => clearTimeout(timer);
  }, [basePath, run]);

  const begin = useCallback(async (params?: Record<string, string>) => {
    setStarting(true);
    try {
      const answer = await startRun(basePath, pipeline.id, params ? { params } : {});
      setRun(answer.run ?? {
        id: answer.runId,
        pipelineId: pipeline.id,
        pipelineVersion: pipeline.version,
        status: answer.status,
        trigger: 'manual',
        runBy: null,
        params: params ?? {},
        queuedAt: new Date().toISOString(),
        startedAt: null,
        finishedAt: null,
        rowsRead: null,
        rowsWritten: null,
        bytesWritten: null,
        nodes: {},
        error: null,
      });
    } catch (e: any) {
      notify.error(e.message);
    } finally {
      setStarting(false);
    }
  }, [basePath, pipeline]);

  const onRun = useCallback(async () => {
    const local = validateDefinition(definition);
    if (local.length) {
      setProblems(local);
      setDialog('problems');
      return;
    }
    if (dirty && !(await save())) {
      return;
    }
    if (definition.parameters.length) {
      setDialog('params');
    } else {
      await begin();
    }
  }, [definition, dirty, save, begin]);

  const onValidate = useCallback(async () => {
    const local = validateDefinition(definition);
    setValidating(true);
    try {
      const remote = await validatePipeline(basePath, definition, kind);
      setProblems(mergeProblems(local, remote));
    } catch {
      setProblems(local);
    } finally {
      setValidating(false);
      setDialog('problems');
    }
  }, [basePath, definition, kind]);

  const addAt = useCallback((type: string, position?: { x: number; y: number }, container?: string | null) => {
    let at = position;
    if (!at) {
      const box = canvasRef.current?.getBoundingClientRect();
      const center = box ? flow.screenToFlowPosition({ x: box.left + box.width / 2, y: box.top + box.height / 2 }) : { x: 0, y: 0 };
      const offset = (definition.nodes.length % 5) * 30;
      at = { x: Math.round((center.x - 60 + offset) / 20) * 20, y: Math.round((center.y - 30 + offset) / 20) * 20 };
    }
    const added = addNode(definition, type, at, container);
    def.set(added.definition);
    setSelected(added.id);
  }, [def, definition, flow]);

  // keyboard: save, undo, redo
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const mod = e.ctrlKey || e.metaKey;
      if (!mod) {
        return;
      }
      const key = e.key.toLowerCase();
      if (key === 's') {
        e.preventDefault();
        if (dirty && !saving) {
          void save();
        }
      } else if (!typing(e.target) && key === 'z') {
        e.preventDefault();
        if (e.shiftKey) {
          def.redo();
        } else {
          def.undo();
        }
      } else if (!typing(e.target) && key === 'y') {
        e.preventDefault();
        def.redo();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [def, dirty, save, saving]);

  const onImportFile = async (file: File | undefined) => {
    if (!file) {
      return;
    }
    try {
      const parsed = pipelineFromXml(await readFileText(file));
      setImported({ name: parsed.name, definition: parsed.definition });
      setDialog('import');
    } catch (e: any) {
      notify.error(e.message);
    }
  };

  const setMode = (mode: PipelineMode) => {
    if (mode !== definition.mode) {
      def.set({ ...definition, mode });
      const strays = definition.nodes.filter((n) => componentOf(n.type)?.mode && componentOf(n.type)?.mode !== mode);
      if (strays.length) {
        notify.info(`${strays.map((n) => n.name).join(', ')} work in ${mode === 'batch' ? 'streaming' : 'batch'} pipelines only`);
      }
    }
  };

  return (
    <div className="tw:flex tw:h-[calc(100vh-44px)] tw:min-h-[480px] tw:overflow-hidden tw:flex-col tw:bg-background tw:text-foreground" data-testid="pipeline-editor">
      <Toolbar
        name={name}
        onRename={setName}
        mode={definition.mode}
        onMode={setMode}
        dirty={dirty}
        saving={saving}
        onSave={() => void save()}
        canUndo={def.canUndo}
        canRedo={def.canRedo}
        onUndo={def.undo}
        onRedo={def.redo}
        onLayout={() => {
          def.set(autoLayout(definition));
          setTimeout(() => flow.fitView({ padding: 0.3, maxZoom: 1.2 }), 0);
        }}
        onValidate={() => void onValidate()}
        validating={validating}
        run={run}
        starting={starting}
        onRun={() => void onRun()}
        onStop={() => run && cancelRun(basePath, run.id).then(() => notify.info('Stopping the run…')).catch((e) => notify.error(e.message))}
        onSchedule={() => setDialog('schedule')}
        onExecutions={() => setDialog('executions')}
        onSettings={() => setDialog('settings')}
        onApi={() => setDialog('api')}
        onExport={() => downloadText(pipelineToXml({
          id: pipeline.id, name, description, version: pipeline.version, definition, schedule: pipeline.schedule,
        }), `${(name || 'pipeline').replace(/[^\w.-]+/g, '_')}.xml`)}
        onImport={() => fileInput.current?.click()}
        scheduleLabel={describeSchedule(pipeline.schedule)}
        component={kind === 'component'}
        onSaveAsComponent={() => setDialog('component')}
      />
      <input
        ref={fileInput}
        type="file"
        accept=".xml,application/xml,text/xml"
        className="tw:hidden"
        data-testid="pipeline-import-file"
        onChange={(e) => {
          void onImportFile(e.target.files?.[0]);
          e.target.value = '';
        }}
      />
      <div className="tw:flex tw:min-h-0 tw:flex-1">
        <aside className="tw:min-h-0 tw:w-56 tw:shrink-0 tw:overflow-hidden tw:border-r tw:bg-card">
          <Palette mode={definition.mode} onAdd={(type) => addAt(type)} kind={kind} self={pipeline.id} customVersion={customVersion} />
        </aside>
        <div className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col">
          <div ref={canvasRef} className="tw:relative tw:min-h-0 tw:flex-1" data-testid="pipeline-canvas">
            <PipelineCanvas
              definition={definition}
              selected={selected}
              runNodes={run?.nodes}
              problems={problems ?? undefined}
              onSelect={setSelected}
              onChange={(next, transient) => def.set(next, transient)}
              onError={(message) => notify.error(message)}
              onDropComponent={addAt}
            />
            {!definition.nodes.length ? (
              <div className="tw:pointer-events-none tw:absolute tw:inset-0 tw:flex tw:items-center tw:justify-center">
                <p className="tw:rounded-lg tw:border tw:border-dashed tw:bg-card/80 tw:px-6 tw:py-4 tw:text-sm tw:text-muted-foreground">
                  Drag a source here to start, or click one in the palette.
                </p>
              </div>
            ) : null}
          </div>
          <PreviewPanel
            node={node}
            preview={preview}
            open={previewOpen}
            onToggle={() => setPreviewOpen((o) => !o)}
            sinkNote={!!node && isSink(node.type)}
            rowless={rowless}
          />
        </div>
        <aside className="tw:w-[340px] tw:shrink-0 tw:overflow-y-auto tw:border-l tw:bg-card">
          <FormSourcesContext.Provider value={formSources}>
            <ConfigPanel
              node={node}
              problems={problems ?? []}
              onChange={(config) => node && def.set(updateNode(definition, node.id, { config }))}
              onRename={(n) => node && def.set(updateNode(definition, node.id, { name: n }))}
              onDelete={() => {
                if (node) {
                  def.set(removeNodes(definition, [node.id]));
                  setSelected(null);
                }
              }}
              onDuplicate={() => {
                if (node) {
                  const copy = duplicateNode(definition, node.id);
                  def.set(copy.definition);
                  setSelected(copy.id);
                }
              }}
            />
          </FormSourcesContext.Provider>
        </aside>
      </div>

      <ScheduleDialog open={dialog === 'schedule'} basePath={basePath} pipeline={pipeline} onClose={() => setDialog(null)} onSaved={(p) => setPipeline({ ...pipeline, schedule: p.schedule, version: p.version ?? pipeline.version })} />
      <ExecutionsDialog open={dialog === 'executions'} basePath={basePath} pipelineId={pipeline.id} onClose={() => setDialog(null)} refreshKey={run?.status} />
      <ApiDialog open={dialog === 'api'} basePath={basePath} pipelineId={pipeline.id} definition={definition} onClose={() => setDialog(null)} />
      <SettingsDialog
        open={dialog === 'settings'}
        definition={definition}
        description={description}
        onClose={() => setDialog(null)}
        onApply={(next, text) => {
          def.set(next);
          setDescription(text);
        }}
      />
      <SaveAsComponentDialog
        open={dialog === 'component'}
        name={name}
        description={description}
        definition={definition}
        onClose={() => setDialog(null)}
        onSave={async (draft) => {
          try {
            const created = await createPipeline(basePath, { ...draft, mode: 'batch', kind: 'component' });
            setDialog(null);
            await loadCustom();
            notify.success(`Component "${created.name}" saved: it is under My components in the palette`);
          } catch (e: any) {
            notify.error(e.message);
          }
        }}
      />
      <ProblemsDialog open={dialog === 'problems'} problems={problems} onClose={() => setDialog(null)} onSelect={setSelected} />
      <RunParamsDialog open={dialog === 'params'} parameters={definition.parameters} onClose={() => setDialog(null)} onRun={(params) => void begin(params)} />
      <FormDialog
        open={dialog === 'import' && !!imported}
        title="Import XML"
        description={imported ? `Replace the components of this pipeline with those of "${imported.name}"? You can undo it.` : undefined}
        okText="Replace"
        onClose={() => setDialog(null)}
        onOk={() => {
          if (imported) {
            def.set(imported.definition);
            setSelected(null);
            setTimeout(() => flow.fitView({ padding: 0.3, maxZoom: 1.2 }), 0);
          }
          setDialog(null);
        }}
      >
        {imported ? <p className="tw:m-0 tw:text-sm">{`${imported.definition.nodes.length} components, ${imported.definition.edges.length} links (${imported.definition.mode}).`}</p> : null}
      </FormDialog>
    </div>
  );
}

export function PipelineEditorPage() {
  const { id } = useParams<{ id: string }>();
  const context = usePlaygroundContext();
  const basePath = context?.basePath || '';
  const [pipeline, setPipeline] = useState<Pipeline | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    setPipeline(null);
    setError(null);
    getPipeline(basePath, id)
      .then((p) => live && setPipeline(p))
      .catch((e) => live && setError(e.message));
    return () => {
      live = false;
    };
  }, [basePath, id]);

  if (error) {
    return (
      <div className="tw:p-6">
        <Alert variant="destructive"><AlertDescription>{error}</AlertDescription></Alert>
        <Button asChild variant="link" className="tw:px-0"><a href="#/pipelines">Back to the pipelines</a></Button>
      </div>
    );
  }
  if (!pipeline) {
    return (
      <div className="tw:flex tw:h-full tw:items-center tw:justify-center" data-testid="pipeline-loading">
        <Spinner className="tw:size-6" />
      </div>
    );
  }
  return (
    <ReactFlowProvider>
      <Editor key={pipeline.id} initial={pipeline} basePath={basePath} />
    </ReactFlowProvider>
  );
}

export default PipelineEditorPage;
