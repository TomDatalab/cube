// Forms: workspace objects of type `form` that capture data into a connection's tables.
//
// A form is a grid of items (the same 12 columns as a dashboard): inputs mapped to columns,
// display items, tables and searches over a table, and buttons. The server runs what touches the
// database (`POST /v1/forms/{id}/run`) from the form as saved: the browser sends values only.

import {
  base, DashboardSummary, failure, Layout, send, summary,
} from './dashboards';

export const FORM_TYPE = 'form';
export const FORM_SCHEMA = 1;
export const FORM_COLUMNS = 12;
// What the server answers at most for a table or a list of options.
export const FORM_MAX_ROWS = 500;

export const INPUT_KINDS = [
  'text', 'textarea', 'number', 'email', 'phone', 'url', 'password', 'date', 'datetime', 'time',
  'checkbox', 'toggle', 'select', 'multiselect', 'radio', 'rating', 'slider', 'color', 'hidden',
] as const;
export const DISPLAY_KINDS = ['heading', 'paragraph', 'image', 'divider', 'spacer'] as const;
export const DATA_KINDS = ['table', 'search'] as const;
export const ACTION_KINDS = ['button'] as const;

export type InputKind = (typeof INPUT_KINDS)[number];
export type FormItemKind = InputKind | (typeof DISPLAY_KINDS)[number] | (typeof DATA_KINDS)[number] | 'button';

export const BUTTON_ACTIONS = ['insert', 'update', 'delete', 'clear', 'refresh', 'url'] as const;
export type ButtonAction = (typeof BUTTON_ACTIONS)[number];
// What a button's action does after it succeeds.
export const AFTER_ACTIONS = ['none', 'clear', 'refresh', 'clearAndRefresh'] as const;
export type AfterAction = (typeof AFTER_ACTIONS)[number];
export const BUTTON_VARIANTS = ['default', 'secondary', 'outline', 'destructive'] as const;
export type ButtonVariant = (typeof BUTTON_VARIANTS)[number];
export const IMAGE_FITS = ['contain', 'cover', 'fill'] as const;
export const ALIGNS = ['left', 'center', 'right'] as const;

export type Choice = { value: string; label: string };

export type FormAction = {
  kind: ButtonAction;
  // insert / update / delete: the table, and the key columns (update / delete).
  table?: string;
  key?: string[];
  // url: where it goes (a new tab).
  url?: string;
  // refresh (and after an action): the table items to reload; none = every table.
  targets?: string[];
  then?: AfterAction;
  confirm?: string;
  successMessage?: string;
};

export type FormItem = {
  id: string;
  kind: FormItemKind;
  layout: Layout;
  label?: string;
  help?: string;
  placeholder?: string;
  // Inputs: the column the value goes to, and the table (none: the table of the button that sends).
  column?: string;
  table?: string;
  required?: boolean;
  readOnly?: boolean;
  defaultValue?: string;
  min?: number;
  max?: number;
  step?: number;
  maxLength?: number;
  pattern?: string;
  options?: Choice[];
  optionsFrom?: { table: string; column: string; labelColumn?: string };
  // Display.
  text?: string;
  level?: 1 | 2 | 3;
  align?: (typeof ALIGNS)[number];
  src?: string;
  alt?: string;
  fit?: (typeof IMAGE_FITS)[number];
  // Tables (table also: the table shown).
  columns?: string[];
  key?: string[];
  searchColumns?: string[];
  allowDelete?: boolean;
  // A click on a row fills the inputs mapped to its columns (to update or delete it).
  pickRow?: boolean;
  pageSize?: number;
  // Search: the table item it filters.
  target?: string;
  buttonLabel?: string;
  // Buttons.
  action?: FormAction;
  variant?: ButtonVariant;
};

export type FormSettings = {
  // A message after a successful action, unless the button has its own.
  successMessage: string;
  // A form wider than this is centered.
  maxWidth: number | null;
};

export type FormContent = { schema: number; connection: string | null; items: FormItem[]; settings: FormSettings };

export type Form = DashboardSummary & { content: FormContent };

export const defaultFormSettings = (): FormSettings => ({ successMessage: 'Saved', maxWidth: 960 });

export const emptyForm = (): FormContent => ({
  schema: FORM_SCHEMA, connection: null, items: [], settings: defaultFormSettings(),
});

// ---- Palette ----

export type PaletteEntry = { kind: FormItemKind; label: string; group: 'Inputs' | 'Choices' | 'Layout' | 'Data' | 'Actions'; size: { w: number; h: number } };

export const PALETTE: PaletteEntry[] = [
  { kind: 'text', label: 'Text box', group: 'Inputs', size: { w: 6, h: 2 } },
  { kind: 'textarea', label: 'Text area', group: 'Inputs', size: { w: 12, h: 4 } },
  { kind: 'number', label: 'Number', group: 'Inputs', size: { w: 4, h: 2 } },
  { kind: 'email', label: 'E-mail', group: 'Inputs', size: { w: 6, h: 2 } },
  { kind: 'phone', label: 'Phone', group: 'Inputs', size: { w: 4, h: 2 } },
  { kind: 'url', label: 'URL', group: 'Inputs', size: { w: 6, h: 2 } },
  { kind: 'password', label: 'Password', group: 'Inputs', size: { w: 4, h: 2 } },
  { kind: 'date', label: 'Date', group: 'Inputs', size: { w: 4, h: 2 } },
  { kind: 'datetime', label: 'Date and time', group: 'Inputs', size: { w: 4, h: 2 } },
  { kind: 'time', label: 'Time', group: 'Inputs', size: { w: 3, h: 2 } },
  { kind: 'color', label: 'Color', group: 'Inputs', size: { w: 3, h: 2 } },
  { kind: 'hidden', label: 'Hidden field', group: 'Inputs', size: { w: 3, h: 1 } },
  { kind: 'checkbox', label: 'Checkbox', group: 'Choices', size: { w: 4, h: 1 } },
  { kind: 'toggle', label: 'Switch', group: 'Choices', size: { w: 4, h: 1 } },
  { kind: 'select', label: 'Dropdown', group: 'Choices', size: { w: 6, h: 2 } },
  { kind: 'multiselect', label: 'Multiple choice', group: 'Choices', size: { w: 6, h: 3 } },
  { kind: 'radio', label: 'Radio buttons', group: 'Choices', size: { w: 6, h: 3 } },
  { kind: 'rating', label: 'Rating', group: 'Choices', size: { w: 4, h: 2 } },
  { kind: 'slider', label: 'Slider', group: 'Choices', size: { w: 6, h: 2 } },
  { kind: 'heading', label: 'Heading', group: 'Layout', size: { w: 12, h: 2 } },
  { kind: 'paragraph', label: 'Text', group: 'Layout', size: { w: 12, h: 2 } },
  { kind: 'image', label: 'Image', group: 'Layout', size: { w: 4, h: 4 } },
  { kind: 'divider', label: 'Divider', group: 'Layout', size: { w: 12, h: 1 } },
  { kind: 'spacer', label: 'Spacer', group: 'Layout', size: { w: 12, h: 1 } },
  { kind: 'table', label: 'Data table', group: 'Data', size: { w: 12, h: 8 } },
  { kind: 'search', label: 'Search', group: 'Data', size: { w: 8, h: 2 } },
  { kind: 'button', label: 'Button', group: 'Actions', size: { w: 3, h: 2 } },
];

export const PALETTE_BY_KIND = new Map(PALETTE.map((p) => [p.kind, p]));

/** The columns a search matches by default: the textual ones. */
export const textColumns = (columns: { name: string; type: string }[]) => columns
  .filter((c) => /char|text|string|clob/i.test(c.type))
  .map((c) => c.name);

export const isInput = (kind: FormItemKind): kind is InputKind => (INPUT_KINDS as readonly string[]).includes(kind);
export const hasChoices = (kind: FormItemKind) => kind === 'select' || kind === 'multiselect' || kind === 'radio';

export function newItemId(kind: FormItemKind, items: { id: string }[]): string {
  const taken = new Set(items.map((i) => i.id));
  for (let n = 1; ; n += 1) {
    const id = `${kind}${n}`;
    if (!taken.has(id)) return id;
  }
}

/** A new item of `kind` where it was dropped (or below the others). */
export function newItem(kind: FormItemKind, at: Partial<Layout>, items: FormItem[]): FormItem {
  const entry = PALETTE_BY_KIND.get(kind);
  const size = entry?.size ?? { w: 6, h: 2 };
  const bottom = items.reduce((y, i) => Math.max(y, i.layout.y + i.layout.h), 0);
  const item: FormItem = {
    id: newItemId(kind, items),
    kind,
    layout: { x: at.x ?? 0, y: at.y ?? bottom, w: size.w, h: size.h },
  };
  if (isInput(kind)) item.label = entry?.label ?? kind;
  if (hasChoices(kind)) item.options = [{ value: 'a', label: 'Option A' }, { value: 'b', label: 'Option B' }];
  if (kind === 'rating') item.max = 5;
  if (kind === 'slider') Object.assign(item, { min: 0, max: 100, step: 1 });
  if (kind === 'heading') Object.assign(item, { text: 'Title', level: 1 });
  if (kind === 'paragraph') item.text = 'Write here what the form is for.';
  if (kind === 'image') item.fit = 'contain';
  if (kind === 'table') Object.assign(item, { label: 'Records', columns: [], key: [], pageSize: 10, pickRow: true });
  if (kind === 'search') Object.assign(item, { placeholder: 'Search…', buttonLabel: 'Search' });
  if (kind === 'button') Object.assign(item, { label: 'Send', variant: 'default', action: { kind: 'insert', then: 'clearAndRefresh' } });
  return item;
}

// ---- Content ----

const num = (v: unknown, fallback: number) => (typeof v === 'number' && Number.isFinite(v) ? v : fallback);
const str = (v: unknown) => (typeof v === 'string' ? v : undefined);
const strs = (v: unknown) => (Array.isArray(v) ? v.filter((x): x is string => typeof x === 'string') : undefined);
const KINDS = new Set<string>([...INPUT_KINDS, ...DISPLAY_KINDS, ...DATA_KINDS, ...ACTION_KINDS]);

/** An item read back: an unknown kind or a missing id leaves it out. */
function parseItem(raw: any, taken: Set<string>): FormItem | null {
  if (!raw || typeof raw !== 'object' || !KINDS.has(raw.kind)) return null;
  const id = str(raw.id)?.trim();
  if (!id || taken.has(id)) return null;
  taken.add(id);
  const l = raw.layout ?? {};
  const w = Math.min(FORM_COLUMNS, Math.max(1, Math.round(num(l.w, 6))));
  const item: FormItem = {
    ...raw,
    id,
    kind: raw.kind,
    layout: {
      x: Math.min(FORM_COLUMNS - w, Math.max(0, Math.round(num(l.x, 0)))),
      y: Math.max(0, Math.round(num(l.y, 0))),
      w,
      h: Math.max(1, Math.round(num(l.h, 2))),
    },
  };
  ['columns', 'key', 'searchColumns'].forEach((k) => {
    if (raw[k] !== undefined) (item as any)[k] = strs(raw[k]) ?? [];
  });
  if (raw.options !== undefined) {
    item.options = Array.isArray(raw.options)
      ? raw.options.filter((o: any) => o && o.value !== undefined).map((o: any) => ({ value: String(o.value), label: String(o.label ?? o.value) }))
      : [];
  }
  if (raw.action !== undefined) {
    const a = raw.action ?? {};
    item.action = {
      ...a,
      kind: (BUTTON_ACTIONS as readonly string[]).includes(a.kind) ? a.kind : 'clear',
      key: strs(a.key),
      targets: strs(a.targets),
    };
  }
  return item;
}

export function parseFormContent(text: string): { content: FormContent; warning?: string } {
  let raw: any;
  try {
    raw = text.trim() ? JSON.parse(text) : {};
  } catch {
    return { content: emptyForm(), warning: 'The saved form could not be read: it opens empty.' };
  }
  const taken = new Set<string>();
  const items = Array.isArray(raw.items) ? raw.items : [];
  const parsed = items.map((i: any) => parseItem(i, taken)).filter(Boolean) as FormItem[];
  const settings = { ...defaultFormSettings(), ...(raw.settings && typeof raw.settings === 'object' ? raw.settings : {}) };
  const dropped = items.length - parsed.length;
  return {
    content: {
      schema: FORM_SCHEMA,
      connection: str(raw.connection) ?? null,
      items: parsed,
      settings,
    },
    warning: dropped ? `${dropped} item(s) of this form could not be read and were left out.` : undefined,
  };
}

export const serializeForm = (c: FormContent) => JSON.stringify({ ...c, schema: FORM_SCHEMA });

/** What a form's setup still lacks, item by item: shown in the designer, before anyone fills it. */
export function formProblems(c: FormContent): { item?: string; message: string }[] {
  const out: { item?: string; message: string }[] = [];
  const writes = c.items.some((i) => i.kind === 'button' && ['insert', 'update', 'delete'].includes(i.action?.kind ?? ''));
  const reads = c.items.some((i) => i.kind === 'table' || i.optionsFrom);
  if ((writes || reads) && !c.connection) out.push({ message: 'Choose the database connection the form uses' });
  const tables = new Set(c.items.filter((i) => i.kind === 'table').map((i) => i.id));
  c.items.forEach((i) => {
    const name = i.label || i.id;
    if (i.kind === 'button' && i.action) {
      const a = i.action;
      if (['insert', 'update', 'delete'].includes(a.kind) && !a.table) out.push({ item: i.id, message: `${name}: choose the table it ${a.kind === 'insert' ? 'inserts into' : `${a.kind}s`}` });
      if ((a.kind === 'update' || a.kind === 'delete') && !a.key?.length) out.push({ item: i.id, message: `${name}: choose the key column(s) that find the row` });
      if (a.kind === 'url' && !a.url) out.push({ item: i.id, message: `${name}: enter the URL it opens` });
    }
    if (i.kind === 'table') {
      if (!i.table) out.push({ item: i.id, message: `${name}: choose the table it shows` });
      else if (!i.columns?.length) out.push({ item: i.id, message: `${name}: choose the columns it shows` });
      if (i.allowDelete && !i.key?.length) out.push({ item: i.id, message: `${name}: deleting rows needs the key column(s)` });
    }
    if (i.kind === 'search' && (!i.target || !tables.has(i.target))) out.push({ item: i.id, message: `${name}: choose the data table it searches` });
    const searched = c.items.find((t) => t.id === i.target);
    if (i.kind === 'search' && searched && !searched.searchColumns?.length) out.push({ item: searched.id, message: `${searched.label || searched.id}: choose the columns its search matches` });
    if (i.optionsFrom && (!i.optionsFrom.table || !i.optionsFrom.column)) out.push({ item: i.id, message: `${name}: choose the table and column of its options` });
  });
  return out;
}

// ---- Values ----

export type Values = Record<string, unknown>;

/** The value an input starts with. */
export function initialValue(item: FormItem): unknown {
  const d = item.defaultValue;
  switch (item.kind) {
    case 'checkbox':
    case 'toggle':
      return d === 'true';
    case 'multiselect':
      return d ? d.split(',').map((s) => s.trim()).filter(Boolean) : [];
    case 'number':
    case 'rating':
    case 'slider':
      return d !== undefined && d !== '' && Number.isFinite(Number(d)) ? Number(d) : null;
    default:
      return d ?? '';
  }
}

export const initialValues = (items: FormItem[]): Values => Object.fromEntries(
  items.filter((i) => isInput(i.kind)).map((i) => [i.id, initialValue(i)]),
);

const blank = (v: unknown) => v === null || v === undefined || (typeof v === 'string' && !v.trim()) || (Array.isArray(v) && !v.length);

/** The browser's checks of the inputs: required, patterns, limits, e-mail. By item id. */
export function validate(items: FormItem[], values: Values): Record<string, string> {
  const errors: Record<string, string> = {};
  items.filter((i) => isInput(i.kind)).forEach((i) => {
    const v = values[i.id];
    const name = i.label || i.column || i.id;
    if (i.required && (blank(v) || ((i.kind === 'checkbox' || i.kind === 'toggle') && v !== true))) {
      errors[i.id] = `${name} is required`;
      return;
    }
    if (blank(v)) return;
    if (typeof v === 'string') {
      if (i.maxLength && v.length > i.maxLength) errors[i.id] = `${name}: at most ${i.maxLength} characters`;
      if (i.kind === 'email' && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(v)) errors[i.id] = `${name}: not an e-mail address`;
      if (i.kind === 'url' && !/^https?:\/\/\S+$/i.test(v)) errors[i.id] = `${name}: not a URL (http:// or https://)`;
      if (i.pattern) {
        try {
          if (!new RegExp(`^(?:${i.pattern})$`).test(v)) errors[i.id] = `${name}: not in the expected format`;
        } catch {
          // A pattern that is not a valid expression checks nothing.
        }
      }
    }
    if (typeof v === 'number') {
      if (i.min !== undefined && v < i.min) errors[i.id] = `${name}: at least ${i.min}`;
      if (i.max !== undefined && v > i.max) errors[i.id] = `${name}: at most ${i.max}`;
    }
  });
  return errors;
}

/** The inputs an action sends, as column → value: those mapped to a column of its table (or of none). */
export function actionValues(items: FormItem[], values: Values, table: string): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  items.forEach((i) => {
    if (!isInput(i.kind) || !i.column?.trim()) return;
    if (i.table && i.table !== table) return;
    const v = values[i.id];
    if (v === undefined) return;
    out[i.column.trim()] = typeof v === 'string' && v === '' && i.kind !== 'text' && i.kind !== 'textarea' ? null : v;
  });
  return out;
}

/** The inputs a picked row fills: each input mapped to one of its columns. */
export function valuesFromRow(items: FormItem[], columns: string[], row: unknown[], current: Values): Values {
  const next = { ...current };
  items.forEach((i) => {
    if (!isInput(i.kind) || !i.column) return;
    const at = columns.indexOf(i.column);
    if (at < 0) return;
    const v = row[at];
    if (i.kind === 'checkbox' || i.kind === 'toggle') next[i.id] = v === true || v === 1 || v === '1' || v === 'true';
    else if (i.kind === 'multiselect') next[i.id] = typeof v === 'string' ? v.split(',').filter(Boolean) : [];
    else if (i.kind === 'number' || i.kind === 'rating' || i.kind === 'slider') next[i.id] = v === null || v === undefined || v === '' ? null : Number(v);
    else next[i.id] = v === null || v === undefined ? '' : String(v);
  });
  return next;
}

// ---- API ----

export async function getForm(basePath: string, id: string): Promise<{ form: Form; warning?: string }> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(id)}`, 'GET');
  if (r.status !== 200) throw failure(r);
  if (r.body?.type !== FORM_TYPE) throw new Error('This object is not a form');
  const { content, warning } = parseFormContent(r.body.encoding === 'utf8' ? r.body.content ?? '' : '');
  return { form: { ...summary(r.body), content }, warning };
}

export type SaveResult = { ok: true; version: number } | { conflict: true } | { error: string };

export async function saveForm(basePath: string, f: { id: string; name: string; version: number; content: FormContent }): Promise<SaveResult> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(f.id)}`, 'PUT', {
    name: f.name.trim(), content: serializeForm(f.content), version: f.version,
  });
  if (r.status === 200) return { ok: true, version: Number(r.body?.version ?? f.version + 1) };
  if (r.status === 409) return { conflict: true };
  return { error: failure(r).message };
}

export async function deleteForm(basePath: string, id: string): Promise<void> {
  const r = await send(`${base(basePath)}/v1/objects/${encodeURIComponent(id)}`, 'DELETE');
  if (r.status !== 204 && r.status !== 200) throw failure(r);
}

export type ConnectionSummary = { name: string; type: string };

/** The connections of the workspace's organization, as the Data Model lists them. */
export async function listConnections(basePath: string, workspaceId: string): Promise<ConnectionSummary[]> {
  const r = await send(`${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/form-connections`, 'GET');
  if (r.status !== 200) throw failure(r);
  return (r.body?.connections ?? []).map((c: any) => ({ name: String(c.name), type: String(c.type ?? '') }));
}

export type TableColumn = { name: string; type: string; primaryKey: boolean };
export type ConnectionTables = { connection: string; type: string; writable: boolean; tables: { name: string; columns: TableColumn[] }[] };

/** A connection's tables, `schema.table` (a schema-less database: the table alone). */
export async function connectionTables(basePath: string, workspaceId: string, connection: string): Promise<ConnectionTables> {
  const r = await send(
    `${base(basePath)}/v1/workspaces/${encodeURIComponent(workspaceId)}/connections/${encodeURIComponent(connection)}/tables`,
    'GET',
  );
  if (r.status !== 200) throw failure(r);
  const tables: ConnectionTables['tables'] = [];
  Object.entries<Record<string, any[]>>(r.body?.tables ?? {}).forEach(([schema, byTable]) => {
    Object.entries(byTable ?? {}).forEach(([table, columns]) => {
      tables.push({
        name: schema && schema !== 'main' && schema !== 'default' ? `${schema}.${table}` : table,
        columns: (columns ?? []).map((c: any) => ({
          name: String(c.name), type: String(c.type ?? ''), primaryKey: Array.isArray(c.attributes) && c.attributes.includes('primaryKey'),
        })),
      });
    });
  });
  tables.sort((a, b) => a.name.localeCompare(b.name));
  return {
    connection: String(r.body?.connection ?? connection), type: String(r.body?.type ?? ''), writable: Boolean(r.body?.writable), tables,
  };
}

export type RunRequest = {
  element: string;
  operation?: 'insert' | 'update' | 'delete' | 'select' | 'options';
  values?: Record<string, unknown>;
  key?: Record<string, unknown>;
  search?: string;
};
export type RunResult = {
  operation: string;
  ok?: boolean;
  columns?: string[];
  rows?: unknown[][];
  truncated?: boolean;
  options?: { value: unknown; label: unknown }[];
};

/** Runs an element of the saved form on the server. */
export async function runForm(basePath: string, id: string, request: RunRequest): Promise<RunResult> {
  const r = await send(`${base(basePath)}/v1/forms/${encodeURIComponent(id)}/run`, 'POST', request);
  if (r.status !== 200) throw failure(r);
  return r.body as RunResult;
}

// ---- XML ----

const esc = (v: unknown) => String(v)
  .replace(/&/g, '&amp;')
  .replace(/</g, '&lt;')
  .replace(/>/g, '&gt;')
  .replace(/"/g, '&quot;');

/** The form as XML: its settings and items, each item's definition as JSON (images embedded). */
export function formXml(f: { name: string; workspaceId?: string; content: FormContent; exportedAt?: Date }): string {
  const at = (f.exportedAt ?? new Date()).toISOString();
  const ws = f.workspaceId ? ` workspace="${esc(f.workspaceId)}"` : '';
  const conn = f.content.connection ? ` connection="${esc(f.content.connection)}"` : '';
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    `<form schema="${FORM_SCHEMA}" name="${esc(f.name)}"${ws}${conn} exportedAt="${at}">`,
    `  <settings>${esc(JSON.stringify(f.content.settings))}</settings>`,
    '  <items>',
    ...f.content.items.map((i) => `    <item id="${esc(i.id)}" kind="${esc(i.kind)}">${esc(JSON.stringify(i))}</item>`),
    '  </items>',
    '</form>',
    '',
  ].join('\n');
}

export const MAX_FORM_XML_BYTES = 40 * 1024 * 1024;

/** A form exported by `formXml`, read back. */
export function parseFormXml(text: string): { name: string; content: FormContent; warnings: string[] } {
  if (text.length > MAX_FORM_XML_BYTES) throw new Error('The file is too large for a form');
  const doc = new DOMParser().parseFromString(text, 'application/xml');
  if (doc.getElementsByTagName('parsererror').length) throw new Error('The file is not valid XML');
  const root = doc.documentElement;
  if (root.tagName !== 'form') throw new Error('This file is not a form export (no <form> element)');
  const warnings: string[] = [];
  const schema = Number(root.getAttribute('schema') ?? FORM_SCHEMA);
  if (schema > FORM_SCHEMA) warnings.push(`The file is from a newer version (schema ${schema}): what this one does not know is left out.`);
  let settings = defaultFormSettings();
  const settingsEl = Array.from(root.children).find((c) => c.tagName === 'settings');
  if (settingsEl?.textContent?.trim()) {
    try {
      settings = { ...settings, ...JSON.parse(settingsEl.textContent) };
    } catch {
      warnings.push('The form\'s settings could not be read: the defaults apply.');
    }
  }
  const raw: unknown[] = [];
  root.querySelectorAll('items > item').forEach((el) => {
    try {
      raw.push(JSON.parse(el.textContent ?? ''));
    } catch {
      warnings.push(`The item ${el.getAttribute('id') ?? ''} could not be read.`);
    }
  });
  const { content, warning } = parseFormContent(JSON.stringify({ connection: root.getAttribute('connection'), items: raw, settings }));
  if (warning) warnings.push(warning);
  return { name: root.getAttribute('name')?.trim() || 'Imported form', content, warnings };
}
