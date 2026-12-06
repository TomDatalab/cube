// The form designer: the ribbon, the grid of items (designed like a dashboard's visuals), the
// Components and Data panes; Preview fills the form as people will.

import { useEffect, useMemo, useRef, useState } from 'react';
import RGL, { Layout as GridItemLayout } from 'react-grid-layout';
import { Prompt } from 'react-router-dom';
import {
  ClipboardList, Copy, Database, Eye, FileDown, FileUp, GripVertical, PencilRuler, Save, Shapes, Trash2, TriangleAlert,
} from 'lucide-react';
import 'react-grid-layout/css/styles.css';
import 'react-resizable/css/styles.css';
import './grid.css';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  Confirm, EmptyState, notify, Spinner, Tag,
} from '@/components/kit';
import { cn } from '@/lib/utils';

import {
  ConnectionSummary, ConnectionTables, connectionTables, deleteForm, Form, FORM_COLUMNS, FormContent, FormItem, FormItemKind, formProblems, formXml,
  getForm, isInput, listConnections, newItem, newItemId, PALETTE_BY_KIND, parseFormXml, saveForm, TableColumn, textColumns,
} from './forms';
import {
  ComponentsPane, FORM_COLUMN_DRAG, FORM_KIND_DRAG, FormDataPane, KIND_ICONS, kindForColumn,
} from './FormPanes';
import {
  DisplayItem, FORM_MARGIN, FORM_ROW_HEIGHT, FormRunner, InputControl, Labeled,
} from './FormRunner';
import type { EditorProps } from './objectKinds';
import { downloadXml, readTextFile, xmlFileName } from './xml';

const Grid = RGL.WidthProvider(RGL);

/** The items with the grid's positions, or the same array when nothing moved. */
export function applyFormLayout(items: FormItem[], layout: GridItemLayout[]): FormItem[] {
  const at = new Map(layout.map((l) => [l.i, l]));
  let changed = false;
  const next = items.map((it) => {
    const l = at.get(it.id);
    if (!l || (l.x === it.layout.x && l.y === it.layout.y && l.w === it.layout.w && l.h === it.layout.h)) return it;
    changed = true;
    return { ...it, layout: { x: l.x, y: l.y, w: l.w, h: l.h } };
  });
  return changed ? next : items;
}

/** A field mapped to a column, of the kind its type suggests. */
export function itemForColumn(table: string, column: TableColumn, at: { x?: number; y?: number }, items: FormItem[]): FormItem {
  const kind = kindForColumn(column);
  const item = newItem(kind, at, items);
  return {
    ...item,
    label: column.name.replace(/_/g, ' ').replace(/^\w/, (c) => c.toUpperCase()),
    column: column.name,
    table,
    ...(kind === 'number' ? { step: 1 } : {}),
  };
}

// An item as the designer shows it: the control, not live.
function DesignPreview({ item }: { item: FormItem }) {
  if (isInput(item.kind)) {
    if (item.kind === 'hidden') {
      return <div className="tw:flex tw:h-full tw:items-center tw:gap-1 tw:text-xs tw:text-muted-foreground">{`Hidden: ${item.column ?? 'no column'}${item.defaultValue ? ` = ${item.defaultValue}` : ''}`}</div>;
    }
    return (
      <Labeled item={item}>
        <InputControl item={item} value={undefined} onChange={() => undefined} disabled options={item.optionsFrom ? [] : item.options ?? []} />
      </Labeled>
    );
  }
  if (item.kind === 'table') {
    return (
      <div className="tw:flex tw:h-full tw:flex-col tw:gap-1 tw:text-xs">
        <span className="tw:text-sm tw:font-medium">{item.label}</span>
        <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col tw:overflow-hidden tw:rounded tw:border tw:border-border">
          <div className="tw:flex tw:gap-3 tw:bg-muted tw:px-2 tw:py-1 tw:font-medium">
            {(item.columns?.length ? item.columns : ['(choose the columns)']).map((c) => <span key={c} className="tw:truncate">{c}</span>)}
          </div>
          <div className="tw:p-2 tw:text-muted-foreground">{item.table ? `Rows of ${item.table}${item.allowDelete ? ' · delete' : ''}${item.pickRow ? ' · click fills the fields' : ''}` : 'Choose the table in its properties'}</div>
        </div>
      </div>
    );
  }
  if (item.kind === 'search') {
    return (
      <Labeled item={item}>
        <div className="tw:flex tw:gap-2">
          <Input disabled placeholder={item.placeholder} aria-label="Search" />
          <Button variant="secondary" disabled>{item.buttonLabel || 'Search'}</Button>
        </div>
      </Labeled>
    );
  }
  if (item.kind === 'button') {
    return (
      <div className="tw:flex tw:h-full tw:items-end">
        <Button variant={item.variant ?? 'default'} className="tw:pointer-events-none tw:w-full" tabIndex={-1}>{item.label || 'Button'}</Button>
      </div>
    );
  }
  if (item.kind === 'spacer') return <div className="tw:h-full tw:rounded tw:border tw:border-dashed tw:border-border/60" />;
  return <DisplayItem item={item} />;
}

// The brand at the top of a filled-in form: the sidebar's logo on a dark card, its light-background
// version otherwise. Both are files of the build, so a publication can put its own brand in place.
function FormLogo() {
  return (
    <div data-testid="form-logo" className="tw:mb-5 tw:flex">
      <img src="./form-logo-light-bg.svg" alt="" className="tw:h-7 tw:w-auto tw:dark:hidden" />
      <img src="./cube-core-logo-adapted_for_dark_bg.svg" alt="" className="tw:hidden tw:h-7 tw:w-auto tw:dark:block" />
    </div>
  );
}

export function FormEditor({
  basePath, id, onDeleted, onSaved,
}: EditorProps) {
  const [form, setForm] = useState<Form | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [warning, setWarning] = useState<string | null>(null);
  const [content, setContent] = useState<FormContent | null>(null);
  const [name, setName] = useState('');
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);
  const [conflict, setConflict] = useState(false);
  const [selected, setSelected] = useState<string | null>(null);
  // A form opens as it is filled in; Design is a click away for whoever can edit it.
  const [mode, setMode] = useState<'design' | 'preview'>('preview');
  const [componentsOpen, setComponentsOpen] = useState(true);
  const [dataOpen, setDataOpen] = useState(true);
  const [connections, setConnections] = useState<ConnectionSummary[] | null>(null);
  const [tables, setTables] = useState<ConnectionTables | null>(null);
  const [tablesLoading, setTablesLoading] = useState(false);
  const [tablesError, setTablesError] = useState<string | null>(null);
  const [reload, setReload] = useState(0);
  const importInput = useRef<HTMLInputElement>(null);
  // The grid's first layout after opening only compacts what was saved: not a change.
  const settled = useRef(false);

  useEffect(() => {
    let live = true;
    setForm(null);
    setLoadError(null);
    settled.current = false;
    getForm(basePath, id).then(
      ({ form: f, warning: w }) => {
        if (!live) return;
        setForm(f);
        setContent(f.content);
        setName(f.name);
        setWarning(w ?? null);
        setDirty(false);
        setConflict(false);
        setMode('preview');
      },
      (e) => live && setLoadError(e?.message || 'Could not open the form'),
    );
    return () => {
      live = false;
    };
  }, [basePath, id, reload]);

  const workspaceId = form?.workspaceId;
  const readOnly = !form?.canWrite;

  useEffect(() => {
    if (!workspaceId || readOnly) return undefined;
    let live = true;
    listConnections(basePath, workspaceId).then(
      (c) => live && setConnections(c),
      (e) => {
        if (!live) return;
        setConnections([]);
        setTablesError(e?.message || 'Could not list the connections');
      },
    );
    return () => {
      live = false;
    };
  }, [basePath, workspaceId, readOnly]);

  const connection = content?.connection ?? null;
  useEffect(() => {
    if (!workspaceId || !connection || readOnly) {
      setTables(null);
      return undefined;
    }
    let live = true;
    setTablesLoading(true);
    setTablesError(null);
    connectionTables(basePath, workspaceId, connection).then(
      (t) => live && setTables(t),
      (e) => live && setTablesError(e?.message || 'Could not read the connection\'s tables'),
    ).finally(() => live && setTablesLoading(false));
    return () => {
      live = false;
    };
  }, [basePath, workspaceId, connection, readOnly]);

  const items = content?.items ?? [];
  const layout = useMemo<GridItemLayout[]>(() => items.map((it) => ({
    i: it.id, ...it.layout, minW: 1, minH: 1,
  })), [items]);
  const problems = useMemo(() => (content ? formProblems(content) : []), [content]);

  if (loadError) return <EmptyState className="tw:mt-12">{loadError}</EmptyState>;
  if (!form || !content) return <div className="tw:flex tw:flex-1 tw:items-center tw:justify-center"><Spinner /></div>;

  const change = (next: FormContent) => {
    setContent(next);
    setDirty(true);
  };
  const changeItems = (next: FormItem[]) => change({ ...content, items: next });
  const updateItem = (item: FormItem) => changeItems(items.map((i) => (i.id === item.id ? item : i)));
  const removeItem = (itemId: string) => {
    changeItems(items.filter((i) => i.id !== itemId));
    if (selected === itemId) setSelected(null);
  };
  const add = (item: FormItem) => {
    changeItems([...items, item]);
    setSelected(item.id);
    setComponentsOpen(true);
  };
  const addKind = (kind: FormItemKind, at: { x?: number; y?: number } = {}) => add(newItem(kind, at, items));
  const duplicate = (item: FormItem) => {
    const copy: FormItem = JSON.parse(JSON.stringify(item));
    copy.id = newItemId(item.kind, items);
    copy.layout = { ...item.layout, y: item.layout.y + item.layout.h };
    add(copy);
  };

  async function save() {
    if (!form || !content) return;
    setSaving(true);
    const r = await saveForm(basePath, {
      id: form.id, name, version: form.version, content,
    });
    setSaving(false);
    if ('ok' in r) {
      setForm({ ...form, name: name.trim(), version: r.version, content });
      setDirty(false);
      notify.success('Form saved');
      onSaved?.({ id: form.id, workspaceId: form.workspaceId, name: name.trim() });
    } else if ('conflict' in r) {
      setConflict(true);
    } else {
      notify.error(r.error);
    }
  }

  async function remove() {
    if (!form) return;
    try {
      await deleteForm(basePath, form.id);
      setDirty(false);
      notify.success(`Deleted "${form.name}"`);
      onDeleted?.();
    } catch (e: any) {
      notify.error(e?.message || 'Could not delete the form');
    }
  }

  function exportXml() {
    if (!form || !content) return;
    downloadXml(formXml({ name, workspaceId: form.workspaceId, content }), xmlFileName(name || 'form'));
  }

  async function importXml(file: File) {
    try {
      const parsed = parseFormXml(await readTextFile(file));
      change(parsed.content);
      setSelected(null);
      notify.success(`Read ${parsed.content.items.length} item(s): save to keep them`);
      parsed.warnings.forEach((w) => notify.info(w));
    } catch (e: any) {
      notify.error(e?.message || 'Could not import the file');
    } finally {
      if (importInput.current) importInput.current.value = '';
    }
  }

  const current = items.find((i) => i.id === selected) ?? null;
  const designing = mode === 'design' && !readOnly;

  const card = (item: FormItem) => {
    const isSelected = item.id === selected;
    return (
      <div
        key={item.id}
        data-testid="form-item"
        data-item-id={item.id}
        onClick={(e) => {
          e.stopPropagation();
          setSelected(item.id);
        }}
        className={cn(
          'tw:group tw:relative tw:flex tw:flex-col tw:rounded-lg tw:border tw:bg-card tw:p-2',
          isSelected ? 'tw:border-primary tw:ring-2 tw:ring-primary/30' : 'tw:border-transparent tw:hover:border-border',
        )}
      >
        <div className={cn('tw:absolute tw:-top-3 tw:right-1 tw:z-10 tw:flex tw:items-center tw:gap-0.5 tw:rounded-md tw:border tw:border-border tw:bg-card tw:px-1 tw:text-muted-foreground tw:shadow-sm', isSelected ? 'tw:flex' : 'tw:hidden tw:group-hover:flex')}>
          <span className="form-drag tw:cursor-grab tw:p-0.5" title="Drag to move" aria-label="Move"><GripVertical className="tw:size-3.5" /></span>
          <span className="tw:p-0.5 tw:text-primary tw:[&_svg]:size-3.5" title={PALETTE_BY_KIND.get(item.kind)?.label}>{KIND_ICONS[item.kind]}</span>
          <button type="button" aria-label="Duplicate item" title="Duplicate" onClick={(e) => { e.stopPropagation(); duplicate(item); }} className="tw:cursor-pointer tw:rounded tw:border-0 tw:bg-transparent tw:p-0.5 tw:hover:text-foreground">
            <Copy className="tw:size-3.5" />
          </button>
          <button type="button" aria-label="Remove item" title="Remove" onClick={(e) => { e.stopPropagation(); removeItem(item.id); }} className="tw:cursor-pointer tw:rounded tw:border-0 tw:bg-transparent tw:p-0.5 tw:hover:text-destructive">
            <Trash2 className="tw:size-3.5" />
          </button>
        </div>
        <div className="tw:pointer-events-none tw:min-h-0 tw:flex-1">
          <DesignPreview item={item} />
        </div>
        {isInput(item.kind) && item.column ? (
          <span className="tw:absolute tw:bottom-0.5 tw:right-1.5 tw:text-[10px] tw:text-muted-foreground">{`→ ${item.column}`}</span>
        ) : null}
      </div>
    );
  };

  return (
    <div className="tw:flex tw:min-h-0 tw:flex-1 tw:flex-col" data-testid="form-editor">
      <Prompt when={dirty} message="This form has changes that are not saved. Leave anyway?" />

      <div className="tw:flex tw:flex-wrap tw:items-center tw:gap-2 tw:border-b tw:border-border tw:bg-card tw:px-4 tw:py-2">
        <ClipboardList className="tw:size-5 tw:text-primary" />
        <Input
          aria-label="Form name"
          value={name}
          disabled={readOnly}
          onChange={(e) => {
            setName(e.target.value);
            setDirty(true);
          }}
          className="tw:h-8 tw:max-w-xs tw:border-transparent tw:bg-transparent tw:text-base tw:font-semibold tw:shadow-none tw:hover:border-border tw:focus-visible:border-border"
        />
        {readOnly ? <Tag title="Your role in this workspace reads forms only: you fill this one in">Fill in</Tag> : null}
        {dirty ? <span className="tw:text-xs tw:text-muted-foreground" data-testid="unsaved">Unsaved changes</span> : null}
        <div className="tw:ml-auto tw:flex tw:items-center tw:gap-2">
          {readOnly ? null : (
            <div className="tw:flex tw:rounded-md tw:border tw:border-border tw:p-0.5" role="tablist" aria-label="Mode">
              {(['design', 'preview'] as const).map((m) => (
                <button
                  key={m}
                  type="button"
                  role="tab"
                  aria-selected={mode === m}
                  data-testid={`mode-${m}`}
                  onClick={() => setMode(m)}
                  className={cn('tw:flex tw:cursor-pointer tw:items-center tw:gap-1 tw:rounded tw:border-0 tw:px-2 tw:py-1 tw:text-xs', mode === m ? 'tw:bg-primary tw:text-primary-foreground' : 'tw:bg-transparent tw:text-foreground/70 tw:hover:bg-accent')}
                >
                  {m === 'design' ? <PencilRuler className="tw:size-3.5" /> : <Eye className="tw:size-3.5" />}
                  {m === 'design' ? 'Design' : 'Preview'}
                </button>
              ))}
            </div>
          )}
          <Button variant="outline" size="icon-sm" onClick={exportXml} aria-label="Export as XML" title="Export as XML (images embedded)" data-testid="export-xml">
            <FileDown />
          </Button>
          {readOnly ? null : (
            <>
              <Confirm title="Replace this form's items with those of an XML file? Nothing is saved until you click Save." okText="Choose file" onConfirm={() => importInput.current?.click()}>
                <Button variant="outline" size="icon-sm" aria-label="Import from XML" title="Import from XML" data-testid="import-xml">
                  <FileUp />
                </Button>
              </Confirm>
              <input
                ref={importInput}
                type="file"
                accept=".xml,application/xml,text/xml"
                className="tw:hidden"
                data-testid="import-xml-file"
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  if (file) importXml(file);
                }}
              />
              <Button variant={componentsOpen ? 'secondary' : 'outline'} size="icon-sm" onClick={() => setComponentsOpen(!componentsOpen)} aria-pressed={componentsOpen} aria-label="Components pane" title="Components pane">
                <Shapes />
              </Button>
              <Button variant={dataOpen ? 'secondary' : 'outline'} size="icon-sm" onClick={() => setDataOpen(!dataOpen)} aria-pressed={dataOpen} aria-label="Data pane" title="Data pane">
                <Database />
              </Button>
              <Confirm title={`Delete the form "${form.name}"? The data it captured stays in the database.`} okText="Delete" onConfirm={remove}>
                <Button variant="outline" size="icon-sm" aria-label="Delete form" title="Delete form"><Trash2 /></Button>
              </Confirm>
              <Button size="icon-sm" onClick={save} disabled={saving || !dirty || !name.trim()} data-testid="save-form" aria-label="Save" title="Save">
                {saving ? <Spinner className="tw:text-current" /> : <Save />}
              </Button>
            </>
          )}
        </div>
      </div>

      {warning ? <div className="tw:mx-4 tw:mt-3 tw:rounded-md tw:border tw:border-border tw:bg-muted tw:px-3 tw:py-2 tw:text-sm">{warning}</div> : null}
      {conflict ? (
        <div role="alert" data-testid="save-conflict" className="tw:mx-4 tw:mt-3 tw:flex tw:flex-wrap tw:items-center tw:gap-3 tw:rounded-md tw:border tw:border-destructive/40 tw:bg-destructive/10 tw:px-3 tw:py-2 tw:text-sm tw:text-destructive">
          Someone saved this form after you opened it. Nothing was overwritten.
          <Button size="sm" variant="outline" onClick={() => setReload((n) => n + 1)}>Open their version</Button>
        </div>
      ) : null}
      {designing && problems.length ? (
        <div data-testid="form-problems" className="tw:mx-4 tw:mt-3 tw:flex tw:gap-2 tw:rounded-md tw:border tw:border-amber-500/40 tw:bg-amber-500/10 tw:px-3 tw:py-2 tw:text-xs">
          <TriangleAlert className="tw:size-4 tw:shrink-0 tw:text-amber-600" />
          <ul className="tw:m-0 tw:list-none tw:p-0">
            {problems.slice(0, 5).map((p, i) => (
              <li key={i}>
                {p.item ? <button type="button" className="tw:cursor-pointer tw:border-0 tw:bg-transparent tw:p-0 tw:text-left tw:underline" onClick={() => setSelected(p.item!)}>{p.message}</button> : p.message}
              </li>
            ))}
            {problems.length > 5 ? <li>{`… and ${problems.length - 5} more`}</li> : null}
          </ul>
        </div>
      ) : null}

      <div className="tw:flex tw:min-h-0 tw:flex-1">
        <div className="dashboard-canvas tw:relative tw:min-w-0 tw:flex-1 tw:overflow-auto tw:p-4" onClick={() => setSelected(null)}>
          {designing ? (
            <div className="tw:mx-auto" style={{ maxWidth: content.settings.maxWidth ?? undefined }}>
              {!items.length ? (
                <EmptyState className="tw:pointer-events-none tw:absolute tw:inset-x-0 tw:top-24">
                  Drag components from the Components pane, or columns from the Data pane, onto the form.
                </EmptyState>
              ) : null}
              <Grid
                className="form-grid tw:min-h-[70vh]"
                layout={layout}
                cols={FORM_COLUMNS}
                rowHeight={FORM_ROW_HEIGHT}
                margin={[FORM_MARGIN, FORM_MARGIN]}
                isDroppable
                droppingItem={{ i: '__dropping__', w: 6, h: 2 }}
                draggableHandle=".form-drag"
                compactType="vertical"
                onDropDragOver={() => (window as any).__formDragSize ?? { w: 6, h: 2 }}
                onLayoutChange={(next) => {
                  const placed = applyFormLayout(items, next.filter((l) => l.i !== '__dropping__'));
                  if (!settled.current) {
                    settled.current = true;
                    if (placed !== items) setContent({ ...content, items: placed });
                  } else if (placed !== items) {
                    changeItems(placed);
                  }
                }}
                onDrop={(_layout, item, event) => {
                  (window as any).__formDragSize = undefined;
                  const at = item ? { x: item.x, y: item.y } : {};
                  const column = event.dataTransfer?.getData(FORM_COLUMN_DRAG);
                  if (column) {
                    try {
                      const { table, column: c } = JSON.parse(column);
                      add(itemForColumn(table, c, at, items));
                    } catch {
                      // Not ours.
                    }
                    return;
                  }
                  const kind = event.dataTransfer?.getData(FORM_KIND_DRAG) as FormItemKind;
                  if (kind && PALETTE_BY_KIND.has(kind)) addKind(kind, at);
                }}
              >
                {items.map(card)}
              </Grid>
            </div>
          ) : (
            <div onClick={(e) => e.stopPropagation()}>
              {dirty ? (
                <div className="tw:mx-auto tw:mb-3 tw:max-w-3xl tw:rounded-md tw:border tw:border-border tw:bg-muted tw:px-3 tw:py-2 tw:text-xs">
                  Unsaved changes: the buttons and tables run the form as saved. Save to try them.
                </div>
              ) : null}
              {items.length ? (
                <div className="tw:mx-auto tw:rounded-xl tw:border tw:border-border tw:bg-card tw:p-6 tw:shadow-sm" style={{ maxWidth: content.settings.maxWidth ? content.settings.maxWidth + 48 : undefined }}>
                  <FormLogo />
                  <FormRunner basePath={basePath} formId={form.id} content={content} stale={dirty} />
                </div>
              ) : <EmptyState>This form has no items yet.</EmptyState>}
            </div>
          )}
        </div>

        {designing ? (
          <>
            {componentsOpen ? (
              <ComponentsPane
                content={content}
                item={current}
                tables={tables}
                onAdd={(k) => addKind(k)}
                onChange={updateItem}
                onRemove={removeItem}
                onClose={() => setComponentsOpen(false)}
              />
            ) : null}
            {dataOpen ? (
              <FormDataPane
                connections={connections}
                connection={connection}
                tables={tables}
                loading={tablesLoading}
                error={tablesError}
                readOnly={readOnly}
                onConnection={(c) => change({ ...content, connection: c })}
                onAddTable={(t) => {
                  const columns = tables?.tables.find((x) => x.name === t)?.columns ?? [];
                  const base = newItem('table', {}, items);
                  add({
                    ...base, table: t, label: t, columns: columns.slice(0, 8).map((c) => c.name), key: columns.filter((c) => c.primaryKey).map((c) => c.name), searchColumns: textColumns(columns),
                  });
                }}
                onAddColumn={(t, c) => add(itemForColumn(t, c, {}, items))}
                onClose={() => setDataOpen(false)}
              />
            ) : null}
          </>
        ) : null}
      </div>
    </div>
  );
}
