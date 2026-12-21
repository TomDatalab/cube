// Every component a pipeline is built from: what it is called, where it sits
// in the palette, its ports, its default configuration, the fields of its form
// and a one-line summary for its node. Types and config keys are the contract
// with the server (docs/superpowers/specs/2026-12-21-data-pipelines-design.md).

import type { LucideIcon } from 'lucide-react';
import {
  Activity, ArrowLeftRight, ArrowUpDown, Cable, ChartNoAxesColumnIncreasing, ClipboardType, Code, Columns3, Combine,
  CopyMinus, Database, DatabaseBackup, FileOutput, Funnel, Globe, HardDrive, ListTree, Merge, PaintBucket, Radio,
  RefreshCw, Rows3, Scissors, Send, ShieldCheck, Sigma, Sparkles, Split, SquareFunction, SquareSplitHorizontal,
  Table2, Timer, Mail, Smartphone, Users, Hash, MessageCircle, SendHorizontal, Webhook, SquareDashed, Puzzle,
  LogIn, LogOut, Cloud,
} from 'lucide-react';

import type { NodeConfig, PipelineMode } from './types';

export type Category = 'custom' | 'source' | 'transform' | 'destination' | 'streaming' | 'control' | 'notify';

export const CATEGORIES: { id: Category; label: string; color: string }[] = [
  { id: 'custom', label: 'My components', color: 'var(--model-pink)' },
  { id: 'source', label: 'Sources', color: 'var(--model-blue)' },
  { id: 'transform', label: 'Transform', color: 'var(--model-violet)' },
  { id: 'destination', label: 'Destinations', color: 'var(--model-green)' },
  { id: 'streaming', label: 'Streaming', color: 'var(--model-amber)' },
  { id: 'control', label: 'Flow', color: 'var(--muted-foreground)' },
  { id: 'notify', label: 'Notifications', color: 'var(--model-teal)' },
];

export const categoryColor = (category: Category) => CATEGORIES.find((c) => c.id === category)?.color ?? 'var(--border)';

// A link of order: from a component's `done` to another's `after` (rows do
// not flow on it; the second runs once the first is done). A container
// stands for every component in it.
export const DONE_PORT = 'done';
export const AFTER_PORT = 'after';
export const CONTAINER = 'control.container';
export const isControlLink = (e: { toPort: string }) => e.toPort === AFTER_PORT;

// The text of a secret the server keeps: it is never sent back, only this.
export const SECRET_MASK = '••••••••';

export type Choice = { value: string; label: string };

type Base = {
  // Dotted path inside the config (`options.delimiter`).
  key: string;
  label: string;
  help?: string;
  placeholder?: string;
  // Shown only when it answers true for the config.
  show?: (config: NodeConfig) => boolean;
  required?: boolean;
};

export type FieldSpec = Base & (
  | { kind: 'text' | 'textarea' | 'code' | 'secret' }
  | { kind: 'number'; min?: number; max?: number; step?: number }
  | { kind: 'boolean' }
  | { kind: 'select'; options: Choice[] }
  // A column of the input on `port` (default `in`), or several.
  | { kind: 'column' | 'columns'; port?: string }
  | { kind: 'connection' }
  // A table of the connection named by the config's `connection`, picked from
  // its list with a search; `allowNew`: a name not in the list is offered too.
  | { kind: 'table'; allowNew?: boolean }
  | { kind: 'storageFile' | 'storageFolder' }
  // A list of rows, each with the fields of `item`.
  | { kind: 'list'; item: FieldSpec[]; addLabel: string }
  // A list of plain strings.
  | { kind: 'strings'; addLabel: string }
);

export type ComponentSpec = {
  type: string;
  label: string;
  description: string;
  category: Category;
  icon: LucideIcon;
  inputs: (config: NodeConfig) => string[];
  outputs: (config: NodeConfig) => string[];
  // Several edges may reach the input (union).
  multiInput?: boolean;
  // Only offered in this mode; both when unset.
  mode?: PipelineMode;
  defaults: () => NodeConfig;
  fields: FieldSpec[];
  summary: (config: NodeConfig) => string;
};

const none = () => [] as string[];
const single = () => ['in'];
const out = () => ['out'];

const opt = (...values: string[]): Choice[] => values.map((v) => ({ value: v, label: v }));
const labelled = (pairs: [string, string][]): Choice[] => pairs.map(([value, label]) => ({ value, label }));

export const READ_FORMATS = labelled([
  ['auto', 'Detect from the extension'], ['csv', 'CSV'], ['tsv', 'TSV'], ['dat', 'DAT (delimited)'], ['txt', 'Text (delimited)'],
  ['fixed', 'Fixed width'], ['parquet', 'Parquet'], ['json', 'JSON'], ['ndjson', 'NDJSON (one JSON per line)'],
  ['xlsx', 'Excel (xlsx)'], ['h5', 'HDF5 (h5)'], ['xml', 'XML'],
]);

export const WRITE_FORMATS = labelled([
  ['parquet', 'Parquet'], ['csv', 'CSV'], ['tsv', 'TSV'], ['dat', 'DAT (delimited)'], ['fixed', 'Fixed width'],
  ['json', 'JSON'], ['ndjson', 'NDJSON'], ['xlsx', 'Excel (xlsx)'], ['h5', 'HDF5 (h5)'], ['xml', 'XML'],
]);

export const FORMAT_EXTENSIONS: Record<string, string> = {
  parquet: 'parquet', csv: 'csv', tsv: 'tsv', dat: 'dat', fixed: 'txt', json: 'json', ndjson: 'ndjson', xlsx: 'xlsx', h5: 'h5', xml: 'xml',
};

export const FILTER_OPS = labelled([
  ['=', 'equals'], ['!=', 'is not'], ['>', 'greater than'], ['>=', 'at least'], ['<', 'less than'], ['<=', 'at most'],
  ['contains', 'contains'], ['starts_with', 'starts with'], ['ends_with', 'ends with'], ['in', 'is one of'],
  ['not_in', 'is none of'], ['is_null', 'is empty'], ['not_null', 'is not empty'], ['between', 'between'], ['regex', 'matches regex'],
]);

// Operators that take no value.
export const NO_VALUE_OPS = new Set(['is_null', 'not_null']);

export const AGG_FNS = labelled([
  ['count', 'Count'], ['count_distinct', 'Count distinct'], ['sum', 'Sum'], ['avg', 'Average'], ['min', 'Minimum'],
  ['max', 'Maximum'], ['median', 'Median'], ['stddev', 'Standard deviation'], ['variance', 'Variance'],
  ['first', 'First'], ['last', 'Last'], ['mode', 'Most frequent'], ['percentile', 'Percentile'], ['string_agg', 'Concatenate text'],
]);

// What a file source reads: the format and its options.
const FILE_READ_FIELDS: FieldSpec[] = [
  { key: 'format', label: 'Format', kind: 'select', options: READ_FORMATS },
  { key: 'options.delimiter', label: 'Delimiter', kind: 'text', placeholder: 'auto (, ; | tab)', show: (c) => ['auto', 'csv', 'tsv', 'dat', 'txt'].includes(c.format) },
  { key: 'options.header', label: 'First row has the column names', kind: 'boolean', show: (c) => ['auto', 'csv', 'tsv', 'dat', 'txt', 'xlsx'].includes(c.format) },
  { key: 'options.skipRows', label: 'Skip rows', kind: 'number', min: 0, show: (c) => ['auto', 'csv', 'tsv', 'dat', 'txt', 'fixed', 'xlsx'].includes(c.format) },
  { key: 'options.quote', label: 'Quote', kind: 'text', placeholder: '"', show: (c) => ['csv', 'tsv', 'dat', 'txt'].includes(c.format) },
  { key: 'options.encoding', label: 'Encoding', kind: 'select', options: opt('utf-8', 'latin-1', 'utf-16'), show: (c) => ['auto', 'csv', 'tsv', 'dat', 'txt', 'fixed'].includes(c.format) },
  {
    key: 'options.fixedWidths',
    label: 'Columns (fixed width)',
    kind: 'list',
    addLabel: 'Add column',
    show: (c) => c.format === 'fixed',
    item: [
      { key: 'name', label: 'Name', kind: 'text' },
      { key: 'start', label: 'Start (1-based)', kind: 'number', min: 1 },
      { key: 'width', label: 'Width', kind: 'number', min: 1 },
    ],
  },
  { key: 'options.sheet', label: 'Sheet', kind: 'text', placeholder: 'first sheet', show: (c) => c.format === 'xlsx' },
  { key: 'options.dataset', label: 'Dataset', kind: 'text', placeholder: '/group/dataset (all 1-D datasets when empty)', show: (c) => c.format === 'h5' },
  { key: 'options.recordPath', label: 'Records at', kind: 'text', placeholder: 'items.item', show: (c) => ['json', 'xml'].includes(c.format) },
  { key: 'options.dateFormat', label: 'Date format', kind: 'text', placeholder: '%Y-%m-%d', show: (c) => ['auto', 'csv', 'tsv', 'dat', 'txt', 'fixed'].includes(c.format) },
];

export const CAST_TYPES = labelled([
  ['string', 'Text'], ['integer', 'Integer'], ['bigint', 'Big integer'], ['double', 'Decimal number (double)'],
  ['decimal(18,2)', 'Decimal (18,2)'], ['boolean', 'Boolean'], ['date', 'Date'], ['timestamp', 'Timestamp'],
  ['time', 'Time'], ['json', 'JSON'],
]);

const INTERVALS = labelled([
  ['1 minute', 'Minute'], ['5 minutes', '5 minutes'], ['15 minutes', '15 minutes'], ['1 hour', 'Hour'],
  ['1 day', 'Day'], ['1 week', 'Week'], ['1 month', 'Month'], ['1 year', 'Year'],
]);

const GENERATOR_KINDS = labelled([
  ['sequence', 'Sequence'], ['random_int', 'Random integer'], ['random_float', 'Random decimal'], ['uuid', 'UUID'],
  ['timestamp', 'Timestamp'], ['choice', 'One of a list'], ['text', 'Random text'],
]);

const generatorColumns: FieldSpec = {
  key: 'columns',
  label: 'Columns',
  kind: 'list',
  addLabel: 'Add column',
  item: [
    { key: 'name', label: 'Name', kind: 'text', required: true },
    { key: 'kind', label: 'Kind', kind: 'select', options: GENERATOR_KINDS },
    { key: 'min', label: 'Min', kind: 'number', show: (c) => ['random_int', 'random_float'].includes(c.kind) },
    { key: 'max', label: 'Max', kind: 'number', show: (c) => ['random_int', 'random_float'].includes(c.kind) },
    { key: 'start', label: 'Start', kind: 'number', show: (c) => c.kind === 'sequence' },
    { key: 'step', label: 'Step', kind: 'number', show: (c) => c.kind === 'sequence' },
    { key: 'values', label: 'Values (comma separated)', kind: 'text', show: (c) => c.kind === 'choice' },
  ],
};

const measures = (port?: string): FieldSpec => ({
  key: 'measures',
  label: 'Measures',
  kind: 'list',
  addLabel: 'Add measure',
  item: [
    { key: 'fn', label: 'Function', kind: 'select', options: AGG_FNS },
    { key: 'column', label: 'Column', kind: 'column', port, show: (m) => m.fn !== 'count' || !!m.column },
    { key: 'param', label: 'Percentile (0-1)', kind: 'number', min: 0, max: 1, step: 0.01, show: (m) => m.fn === 'percentile' },
    { key: 'as', label: 'Output name', kind: 'text' },
  ],
});

const headers: FieldSpec = {
  key: 'headers',
  label: 'Headers',
  kind: 'list',
  addLabel: 'Add header',
  item: [
    { key: 'name', label: 'Name', kind: 'text' },
    { key: 'value', label: 'Value', kind: 'secret' },
  ],
};

const WHEN = labelled([['success', 'When the run succeeds'], ['failure', 'When the run fails'], ['always', 'Always (success or failure)']]);
const whenLabel = (w: unknown) => (w === 'failure' ? 'on failure' : w === 'always' ? 'always' : 'on success');

/** The fields every notification has: when it goes, its title and text. */
function notifyCommon(title: boolean): FieldSpec[] {
  const placeholders = 'Placeholders: {pipeline} {status} {error} {rowsRead} {rowsWritten} {outputs} {duration} {date} {time} {run}';
  return [
    { key: 'when', label: 'Send', kind: 'select', options: WHEN, help: 'Link components to its "after" port to send it once they are done.' },
    ...(title ? [{ key: 'subject', label: 'Title', kind: 'text', placeholder: 'Pipeline {pipeline}: {status}' } as FieldSpec] : []),
    { key: 'message', label: 'Message', kind: 'textarea', help: `Empty: a summary of the run. ${placeholders}` },
  ];
}

const count = (n: number | undefined, one: string, many = `${one}s`) => `${n ?? 0} ${(n ?? 0) === 1 ? one : many}`;
const list = (values: unknown[] | undefined, max = 3) => {
  const items = (values ?? []).filter((v) => v != null && v !== '').map(String);
  return items.length > max ? `${items.slice(0, max).join(', ')} +${items.length - max}` : items.join(', ');
};
const short = (text: string | undefined, max = 40) => {
  const t = (text ?? '').replace(/\s+/g, ' ').trim();
  return t.length > max ? `${t.slice(0, max - 1)}…` : t;
};

const COMPONENTS: ComponentSpec[] = [
  // ---- sources ----
  {
    type: 'source.connection',
    label: 'Database',
    description: 'Read a table or a SELECT from a connection; your access rules apply.',
    category: 'source',
    icon: Database,
    inputs: none,
    outputs: out,
    defaults: () => ({ connection: '', mode: 'table', table: '', sql: '' }),
    fields: [
      { key: 'connection', label: 'Connection', kind: 'connection', required: true },
      { key: 'mode', label: 'Read', kind: 'select', options: labelled([['table', 'A table'], ['sql', 'A SQL query']]) },
      { key: 'table', label: 'Table', kind: 'table', placeholder: 'Choose a table', show: (c) => c.mode !== 'sql', required: true },
      { key: 'sql', label: 'SQL', kind: 'code', placeholder: 'SELECT * FROM …', show: (c) => c.mode === 'sql', required: true },
    ],
    summary: (c) => (c.connection ? `${c.connection} · ${c.mode === 'sql' ? short(c.sql, 28) : c.table || 'table?'}` : 'Choose a connection'),
  },
  {
    type: 'source.storage',
    label: 'File',
    description: 'Read files of the Storage: CSV, DAT, fixed width, Parquet, JSON, Excel, HDF5, XML.',
    category: 'source',
    icon: HardDrive,
    inputs: none,
    outputs: out,
    defaults: () => ({ path: '', format: 'auto', options: { header: true, delimiter: '' } }),
    fields: [
      { key: 'path', label: 'File', kind: 'storageFile', required: true, help: 'A glob like public/raw/*.csv reads every match.' },
      ...FILE_READ_FIELDS,
    ],
    summary: (c) => (c.path ? `${short(String(c.path).split('/').pop(), 26)} · ${c.format}` : 'Choose a file'),
  },
  {
    type: 'source.azure',
    label: 'Azure Storage',
    description: 'Read the files of an Azure Storage connection, any number of them (CSV, DAT, Parquet, JSON, HDF5, XML).',
    category: 'source',
    icon: Cloud,
    inputs: none,
    outputs: out,
    defaults: () => ({ connection: '', container: '', prefix: '', pattern: '*', read: 'files', format: 'auto', options: { header: true, delimiter: '' } }),
    fields: [
      { key: 'connection', label: 'Connection', kind: 'connection', required: true, help: 'An Azure Storage connection of Data Sources.' },
      { key: 'container', label: 'Container', kind: 'text', required: true, placeholder: 'raw' },
      { key: 'prefix', label: 'Folder (prefix)', kind: 'text', placeholder: 'das/2026/12/21/', help: 'Every file under it, at any level.' },
      { key: 'pattern', label: 'File names', kind: 'text', placeholder: '*.h5', help: 'A glob on the file name; * reads them all.' },
      {
        key: 'read',
        label: 'Read',
        kind: 'select',
        options: labelled([['files', 'Whole files'], ['headers', 'HDF5 headers only']]),
        help: 'Headers only: one row per file with its HDF5 attributes and datasets, read without downloading the file.',
      },
      // what is read from whole files; a headers-only read has no format
      ...FILE_READ_FIELDS.map((f) => ({ ...f, show: (c: NodeConfig) => c.read !== 'headers' && (f.show ? f.show(c) : true) })),
    ],
    summary: (c) => (c.container ? `${short(`${c.container}/${c.prefix ?? ''}${c.pattern || '*'}`, 30)} · ${c.format}` : 'Choose a container'),
  },
  {
    type: 'source.http',
    label: 'HTTP API',
    description: 'Call a REST endpoint and read its records, page after page.',
    category: 'source',
    icon: Globe,
    inputs: none,
    outputs: out,
    defaults: () => ({
      url: '', method: 'GET', headers: [], body: '', recordPath: '', format: 'json', pagination: { kind: 'none', param: 'page', size: 100, maxPages: 10 },
    }),
    fields: [
      { key: 'url', label: 'URL', kind: 'text', placeholder: 'https://api.example.com/items', required: true },
      { key: 'method', label: 'Method', kind: 'select', options: opt('GET', 'POST') },
      headers,
      { key: 'body', label: 'Body', kind: 'code', show: (c) => c.method === 'POST' },
      { key: 'format', label: 'Answer format', kind: 'select', options: labelled([['json', 'JSON'], ['ndjson', 'NDJSON'], ['csv', 'CSV']]) },
      { key: 'recordPath', label: 'Records at', kind: 'text', placeholder: 'data.items', show: (c) => c.format === 'json' },
      { key: 'pagination.kind', label: 'Pagination', kind: 'select', options: labelled([['none', 'None'], ['page', 'Page number'], ['offset', 'Offset']]) },
      { key: 'pagination.param', label: 'Page parameter', kind: 'text', show: (c) => c.pagination?.kind !== 'none' },
      { key: 'pagination.size', label: 'Page size', kind: 'number', min: 1, show: (c) => c.pagination?.kind === 'offset' },
      { key: 'pagination.maxPages', label: 'Pages at most', kind: 'number', min: 1, show: (c) => c.pagination?.kind !== 'none' },
    ],
    summary: (c) => (c.url ? `${c.method} ${short(String(c.url).replace(/^https?:\/\//, ''), 30)}` : 'Set the URL'),
  },
  {
    type: 'source.inline',
    label: 'Typed data',
    description: 'Rows typed or pasted in the editor (CSV).',
    category: 'source',
    icon: ClipboardType,
    inputs: none,
    outputs: out,
    defaults: () => ({ format: 'csv', text: 'id,name\n1,Alpha\n2,Beta' }),
    fields: [{ key: 'text', label: 'CSV (first line: column names)', kind: 'textarea', required: true }],
    summary: (c) => count(Math.max(0, String(c.text ?? '').trim().split('\n').length - 1), 'row'),
  },
  {
    type: 'source.generator',
    label: 'Generator',
    description: 'Synthetic rows for tests and demos.',
    category: 'source',
    icon: Sparkles,
    inputs: none,
    outputs: out,
    defaults: () => ({
      rows: 1000,
      columns: [
        { name: 'id', kind: 'sequence', start: 1, step: 1 },
        { name: 'value', kind: 'random_float', min: 0, max: 100 },
        { name: 'at', kind: 'timestamp' },
      ],
    }),
    fields: [{ key: 'rows', label: 'Rows', kind: 'number', min: 1 }, generatorColumns],
    summary: (c) => `${Number(c.rows ?? 0).toLocaleString('en-US')} rows · ${count(c.columns?.length, 'column')}`,
  },
  // ---- transformations ----
  {
    type: 'transform.filter',
    label: 'Filter',
    description: 'Keep the rows that match the rules.',
    category: 'transform',
    icon: Funnel,
    inputs: single,
    outputs: out,
    defaults: () => ({ mode: 'rules', match: 'all', rules: [{ column: '', op: '=', value: '' }], condition: '' }),
    fields: [
      { key: 'mode', label: 'Write', kind: 'select', options: labelled([['rules', 'Rules'], ['sql', 'A SQL condition']]) },
      { key: 'match', label: 'Keep rows matching', kind: 'select', options: labelled([['all', 'all the rules'], ['any', 'any rule']]), show: (c) => c.mode !== 'sql' },
      {
        key: 'rules',
        label: 'Rules',
        kind: 'list',
        addLabel: 'Add rule',
        show: (c) => c.mode !== 'sql',
        item: [
          { key: 'column', label: 'Column', kind: 'column' },
          { key: 'op', label: 'Operator', kind: 'select', options: FILTER_OPS },
          { key: 'value', label: 'Value', kind: 'text', show: (r) => !NO_VALUE_OPS.has(r.op), placeholder: 'between: 1,10 · in: a,b' },
        ],
      },
      { key: 'condition', label: 'Condition', kind: 'code', placeholder: "amount > 0 AND country = 'BR'", show: (c) => c.mode === 'sql' },
    ],
    summary: (c) => (c.mode === 'sql' ? short(c.condition, 34) || 'Write a condition' : count(c.rules?.length, 'rule')),
  },
  {
    type: 'transform.select',
    label: 'Select columns',
    description: 'Keep, drop, rename and reorder columns.',
    category: 'transform',
    icon: Columns3,
    inputs: single,
    outputs: out,
    defaults: () => ({ columns: [] }),
    fields: [{
      key: 'columns',
      label: 'Columns (in output order)',
      kind: 'list',
      addLabel: 'Add column',
      item: [
        { key: 'name', label: 'Column', kind: 'column' },
        { key: 'as', label: 'Rename to', kind: 'text' },
        { key: 'keep', label: 'Keep', kind: 'boolean' },
      ],
    }],
    summary: (c) => count((c.columns ?? []).filter((x: any) => x.keep !== false).length, 'column'),
  },
  {
    type: 'transform.derive',
    label: 'Derived column',
    description: 'Add or replace columns computed from an expression.',
    category: 'transform',
    icon: SquareFunction,
    inputs: single,
    outputs: out,
    defaults: () => ({ columns: [{ name: 'new_column', expression: '' }] }),
    fields: [{
      key: 'columns',
      label: 'Columns',
      kind: 'list',
      addLabel: 'Add column',
      item: [
        { key: 'name', label: 'Name', kind: 'text' },
        { key: 'expression', label: 'Expression', kind: 'code', placeholder: 'price * quantity' },
      ],
    }],
    summary: (c) => list((c.columns ?? []).map((x: any) => x.name)) || 'Add a column',
  },
  {
    type: 'transform.convert',
    label: 'Convert types',
    description: 'Change the data type of columns (text to number, date, …).',
    category: 'transform',
    icon: ArrowLeftRight,
    inputs: single,
    outputs: out,
    defaults: () => ({ columns: [], onError: 'null' }),
    fields: [
      {
        key: 'columns',
        label: 'Columns',
        kind: 'list',
        addLabel: 'Add column',
        item: [
          { key: 'name', label: 'Column', kind: 'column' },
          { key: 'type', label: 'To', kind: 'select', options: CAST_TYPES },
          { key: 'format', label: 'Format (dates)', kind: 'text', placeholder: '%d/%m/%Y', show: (r) => ['date', 'timestamp', 'time'].includes(r.type) },
        ],
      },
      { key: 'onError', label: 'When a value does not convert', kind: 'select', options: labelled([['null', 'Leave it empty'], ['fail', 'Fail the run']]) },
    ],
    summary: (c) => (c.columns?.length ? list((c.columns ?? []).map((x: any) => `${x.name}→${x.type}`), 2) : 'Choose columns'),
  },
  {
    type: 'transform.aggregate',
    label: 'Aggregate',
    description: 'Group rows and compute totals, averages, counts…',
    category: 'transform',
    icon: Sigma,
    inputs: single,
    outputs: out,
    defaults: () => ({ groupBy: [], timeBucket: null, measures: [{ column: '', fn: 'count', as: 'count' }] }),
    fields: [
      { key: 'groupBy', label: 'Group by', kind: 'columns' },
      { key: 'timeBucket.column', label: 'Time bucket: column', kind: 'column', help: 'Optional: group a timestamp by minute, hour, day…' },
      { key: 'timeBucket.interval', label: 'Time bucket: interval', kind: 'select', options: INTERVALS, show: (c) => !!c.timeBucket?.column },
      measures(),
    ],
    summary: (c) => {
      const by = list([...(c.groupBy ?? []), c.timeBucket?.column ? `${c.timeBucket.column}/${c.timeBucket.interval ?? '1 day'}` : null], 2);
      return `${count(c.measures?.length, 'measure')}${by ? ` by ${by}` : ''}`;
    },
  },
  {
    type: 'transform.sort',
    label: 'Sort',
    description: 'Order the rows.',
    category: 'transform',
    icon: ArrowUpDown,
    inputs: single,
    outputs: out,
    defaults: () => ({ keys: [{ column: '', desc: false, nullsFirst: false }] }),
    fields: [{
      key: 'keys',
      label: 'Sort by',
      kind: 'list',
      addLabel: 'Add key',
      item: [
        { key: 'column', label: 'Column', kind: 'column' },
        { key: 'desc', label: 'Descending', kind: 'boolean' },
        { key: 'nullsFirst', label: 'Empty first', kind: 'boolean' },
      ],
    }],
    summary: (c) => list((c.keys ?? []).map((k: any) => `${k.column}${k.desc ? ' ↓' : ' ↑'}`)) || 'Choose columns',
  },
  {
    type: 'transform.distinct',
    label: 'Remove duplicates',
    description: 'Keep one row per key (or per whole row).',
    category: 'transform',
    icon: CopyMinus,
    inputs: single,
    outputs: out,
    defaults: () => ({ columns: [] }),
    fields: [{ key: 'columns', label: 'Key columns (empty: the whole row)', kind: 'columns' }],
    summary: (c) => (c.columns?.length ? `by ${list(c.columns)}` : 'whole row'),
  },
  {
    type: 'transform.join',
    label: 'Join',
    description: 'Combine two inputs by key columns (inner, left, full…).',
    category: 'transform',
    icon: Merge,
    inputs: () => ['left', 'right'],
    outputs: out,
    defaults: () => ({ kind: 'inner', on: [{ left: '', right: '' }] }),
    fields: [
      {
        key: 'kind',
        label: 'Join',
        kind: 'select',
        options: labelled([
          ['inner', 'Inner (matching rows)'], ['left', 'Left (all of left)'], ['right', 'Right (all of right)'],
          ['full', 'Full (all rows)'], ['semi', 'Semi (left rows with a match)'], ['anti', 'Anti (left rows without a match)'],
        ]),
      },
      {
        key: 'on',
        label: 'Match on',
        kind: 'list',
        addLabel: 'Add key',
        item: [
          { key: 'left', label: 'Left column', kind: 'column', port: 'left' },
          { key: 'right', label: 'Right column', kind: 'column', port: 'right' },
        ],
      },
    ],
    summary: (c) => `${c.kind} · ${list((c.on ?? []).map((p: any) => (p.left === p.right ? p.left : `${p.left}=${p.right}`)), 2) || 'keys?'}`,
  },
  {
    type: 'transform.union',
    label: 'Union',
    description: 'Stack the rows of several inputs.',
    category: 'transform',
    icon: Combine,
    inputs: single,
    multiInput: true,
    outputs: out,
    defaults: () => ({ byName: true, distinct: false }),
    fields: [
      { key: 'byName', label: 'Match columns by name', kind: 'boolean' },
      { key: 'distinct', label: 'Remove duplicate rows', kind: 'boolean' },
    ],
    summary: (c) => `${c.byName ? 'by name' : 'by position'}${c.distinct ? ' · distinct' : ''}`,
  },
  {
    type: 'transform.split',
    label: 'Conditional split',
    description: 'Route rows to different outputs by condition.',
    category: 'transform',
    icon: Split,
    inputs: single,
    outputs: (c) => [...(c.branches ?? []).map((b: any) => b.name).filter(Boolean), 'default'],
    defaults: () => ({ branches: [{ name: 'matched', condition: '' }] }),
    fields: [{
      key: 'branches',
      label: 'Outputs (first match wins; the rest go to default)',
      kind: 'list',
      addLabel: 'Add output',
      item: [
        { key: 'name', label: 'Output', kind: 'text' },
        { key: 'condition', label: 'Condition', kind: 'code', placeholder: 'amount > 1000' },
      ],
    }],
    summary: (c) => `${count((c.branches ?? []).length + 1, 'output')}`,
  },
  {
    type: 'transform.pivot',
    label: 'Pivot',
    description: 'Turn the values of a column into columns.',
    category: 'transform',
    icon: Table2,
    inputs: single,
    outputs: out,
    defaults: () => ({ index: [], column: '', value: '', fn: 'sum' }),
    fields: [
      { key: 'index', label: 'Rows', kind: 'columns' },
      { key: 'column', label: 'Columns from', kind: 'column' },
      { key: 'value', label: 'Values', kind: 'column' },
      { key: 'fn', label: 'Function', kind: 'select', options: AGG_FNS.filter((f) => !['percentile', 'string_agg', 'mode'].includes(f.value)) },
    ],
    summary: (c) => (c.column ? `${c.fn}(${c.value}) by ${c.column}` : 'Choose columns'),
  },
  {
    type: 'transform.unpivot',
    label: 'Unpivot',
    description: 'Turn columns into name/value rows.',
    category: 'transform',
    icon: Rows3,
    inputs: single,
    outputs: out,
    defaults: () => ({ columns: [], nameAs: 'name', valueAs: 'value' }),
    fields: [
      { key: 'columns', label: 'Columns to unpivot', kind: 'columns' },
      { key: 'nameAs', label: 'Name column', kind: 'text' },
      { key: 'valueAs', label: 'Value column', kind: 'text' },
    ],
    summary: (c) => (c.columns?.length ? count(c.columns.length, 'column') : 'Choose columns'),
  },
  {
    type: 'transform.window',
    label: 'Window',
    description: 'Rank, running totals, moving averages, previous/next values.',
    category: 'transform',
    icon: ChartNoAxesColumnIncreasing,
    inputs: single,
    outputs: out,
    defaults: () => ({ partitionBy: [], orderBy: [{ column: '', desc: false }], functions: [{ fn: 'row_number', column: '', as: 'row_number', size: 3 }] }),
    fields: [
      { key: 'partitionBy', label: 'Partition by', kind: 'columns' },
      {
        key: 'orderBy',
        label: 'Order by',
        kind: 'list',
        addLabel: 'Add key',
        item: [{ key: 'column', label: 'Column', kind: 'column' }, { key: 'desc', label: 'Descending', kind: 'boolean' }],
      },
      {
        key: 'functions',
        label: 'Functions',
        kind: 'list',
        addLabel: 'Add function',
        item: [
          {
            key: 'fn',
            label: 'Function',
            kind: 'select',
            options: labelled([
              ['row_number', 'Row number'], ['rank', 'Rank'], ['dense_rank', 'Dense rank'], ['percent_rank', 'Percent rank'],
              ['lag', 'Previous value'], ['lead', 'Next value'], ['running_sum', 'Running total'],
              ['running_avg', 'Running average'], ['moving_avg', 'Moving average'],
            ]),
          },
          { key: 'column', label: 'Column', kind: 'column', show: (f) => !['row_number', 'rank', 'dense_rank', 'percent_rank'].includes(f.fn) },
          { key: 'size', label: 'Rows (window / offset)', kind: 'number', min: 1, show: (f) => ['moving_avg', 'lag', 'lead'].includes(f.fn) },
          { key: 'as', label: 'Output name', kind: 'text' },
        ],
      },
    ],
    summary: (c) => list((c.functions ?? []).map((f: any) => f.fn)) || 'Add a function',
  },
  {
    type: 'transform.fill',
    label: 'Fill empty values',
    description: 'Replace empty values with a constant, the previous or next value, the mean or zero.',
    category: 'transform',
    icon: PaintBucket,
    inputs: single,
    outputs: out,
    defaults: () => ({ columns: [{ name: '', strategy: 'value', value: '' }] }),
    fields: [{
      key: 'columns',
      label: 'Columns',
      kind: 'list',
      addLabel: 'Add column',
      item: [
        { key: 'name', label: 'Column', kind: 'column' },
        { key: 'strategy', label: 'Fill with', kind: 'select', options: labelled([['value', 'A value'], ['previous', 'Previous value'], ['next', 'Next value'], ['mean', 'The mean'], ['zero', 'Zero']]) },
        { key: 'value', label: 'Value', kind: 'text', show: (r) => r.strategy === 'value' },
      ],
    }],
    summary: (c) => list((c.columns ?? []).map((x: any) => x.name)) || 'Choose columns',
  },
  {
    type: 'transform.split_column',
    label: 'Split column',
    description: 'Split a text column into several by a delimiter.',
    category: 'transform',
    icon: SquareSplitHorizontal,
    inputs: single,
    outputs: out,
    defaults: () => ({ column: '', delimiter: ',', into: ['part_1', 'part_2'], keep: false }),
    fields: [
      { key: 'column', label: 'Column', kind: 'column' },
      { key: 'delimiter', label: 'Delimiter', kind: 'text' },
      { key: 'into', label: 'New columns', kind: 'strings', addLabel: 'Add column' },
      { key: 'keep', label: 'Keep the original column', kind: 'boolean' },
    ],
    summary: (c) => (c.column ? `${c.column} → ${count(c.into?.length, 'column')}` : 'Choose a column'),
  },
  {
    type: 'transform.flatten',
    label: 'Flatten',
    description: 'Unnest a JSON list or object column into rows and columns.',
    category: 'transform',
    icon: ListTree,
    inputs: single,
    outputs: out,
    defaults: () => ({ column: '' }),
    fields: [{ key: 'column', label: 'Column', kind: 'column' }],
    summary: (c) => c.column || 'Choose a column',
  },
  {
    type: 'transform.limit',
    label: 'Limit / sample',
    description: 'Keep the first rows or a random sample.',
    category: 'transform',
    icon: Scissors,
    inputs: single,
    outputs: out,
    defaults: () => ({ rows: 1000, samplePercent: null }),
    fields: [
      { key: 'rows', label: 'Rows at most', kind: 'number', min: 1 },
      { key: 'samplePercent', label: 'Random sample (%)', kind: 'number', min: 0, max: 100, help: 'Empty: the first rows.' },
    ],
    summary: (c) => (c.samplePercent ? `${c.samplePercent}% sample` : `first ${Number(c.rows ?? 0).toLocaleString('en-US')}`),
  },
  {
    type: 'transform.quality',
    label: 'Data quality',
    description: 'Check values (not empty, unique, range, pattern) and fail, drop or flag bad rows.',
    category: 'transform',
    icon: ShieldCheck,
    inputs: single,
    outputs: out,
    defaults: () => ({ rules: [{ column: '', check: 'not_null' }], action: 'flag' }),
    fields: [
      {
        key: 'rules',
        label: 'Checks',
        kind: 'list',
        addLabel: 'Add check',
        item: [
          { key: 'column', label: 'Column', kind: 'column' },
          { key: 'check', label: 'Check', kind: 'select', options: labelled([['not_null', 'Not empty'], ['unique', 'Unique'], ['range', 'In a range'], ['regex', 'Matches a pattern'], ['in_set', 'One of a list']]) },
          { key: 'min', label: 'Min', kind: 'number', show: (r) => r.check === 'range' },
          { key: 'max', label: 'Max', kind: 'number', show: (r) => r.check === 'range' },
          { key: 'pattern', label: 'Pattern', kind: 'text', show: (r) => r.check === 'regex' },
          { key: 'values', label: 'Values (comma separated)', kind: 'text', show: (r) => r.check === 'in_set' },
        ],
      },
      { key: 'action', label: 'Bad rows', kind: 'select', options: labelled([['flag', 'Flag them (_quality_errors)'], ['drop', 'Drop them'], ['fail', 'Fail the run']]) },
    ],
    summary: (c) => `${count(c.rules?.length, 'check')} · ${c.action}`,
  },
  {
    type: 'transform.sql',
    label: 'SQL',
    description: 'Any SELECT over the input (table "input"; join: "left", "right").',
    category: 'transform',
    icon: Code,
    inputs: single,
    outputs: out,
    defaults: () => ({ sql: 'SELECT * FROM input' }),
    fields: [{ key: 'sql', label: 'SQL', kind: 'code', required: true }],
    summary: (c) => short(c.sql, 34),
  },
  // ---- destinations ----
  {
    type: 'sink.storage',
    label: 'Write file',
    description: 'Write to the Storage as Parquet, CSV, DAT, fixed width, JSON, Excel, HDF5 or XML.',
    category: 'destination',
    icon: FileOutput,
    inputs: single,
    outputs: none,
    defaults: () => ({ folder: '', fileName: '{pipeline}-{date}', format: 'parquet', compression: 'zstd', options: { header: true, delimiter: '' }, mode: 'overwrite' }),
    fields: [
      { key: 'folder', label: 'Folder', kind: 'storageFolder', required: true },
      { key: 'fileName', label: 'File name', kind: 'text', help: 'Placeholders: {pipeline} {run} {date} {time} {window}. The extension is added.' },
      { key: 'format', label: 'Format', kind: 'select', options: WRITE_FORMATS },
      { key: 'compression', label: 'Compression', kind: 'select', options: opt('zstd', 'snappy', 'gzip', 'none'), show: (c) => c.format === 'parquet' },
      { key: 'options.delimiter', label: 'Delimiter', kind: 'text', placeholder: 'default for the format', show: (c) => ['csv', 'tsv', 'dat'].includes(c.format) },
      { key: 'options.header', label: 'Write the column names', kind: 'boolean', show: (c) => ['csv', 'tsv', 'dat', 'xlsx'].includes(c.format) },
      {
        key: 'options.fixedWidths',
        label: 'Columns (fixed width)',
        kind: 'list',
        addLabel: 'Add column',
        show: (c) => c.format === 'fixed',
        item: [{ key: 'name', label: 'Column', kind: 'column' }, { key: 'width', label: 'Width', kind: 'number', min: 1 }],
      },
      { key: 'options.dataset', label: 'Group', kind: 'text', placeholder: '/ (one dataset per column)', show: (c) => c.format === 'h5' },
      { key: 'options.rowElement', label: 'Row element', kind: 'text', placeholder: 'row', show: (c) => c.format === 'xml' },
      { key: 'mode', label: 'When the file exists', kind: 'select', options: labelled([['overwrite', 'Replace it'], ['new', 'Write a new file']]) },
    ],
    summary: (c) => (c.folder ? `${short(`${c.folder}/${c.fileName}`, 26)}.${FORMAT_EXTENSIONS[c.format] ?? c.format}` : 'Choose a folder'),
  },
  {
    type: 'sink.connection',
    label: 'Write table',
    description: 'Load into a table of a connection (append, replace, upsert…). Needs "Write with SQL".',
    category: 'destination',
    icon: DatabaseBackup,
    inputs: single,
    outputs: none,
    defaults: () => ({ connection: '', table: '', mode: 'append', keys: [], batchSize: 1000 }),
    fields: [
      { key: 'connection', label: 'Connection', kind: 'connection', required: true },
      { key: 'table', label: 'Table', kind: 'table', allowNew: true, placeholder: 'Choose or name a table', required: true },
      {
        key: 'mode',
        label: 'Load',
        kind: 'select',
        options: labelled([
          ['append', 'Append rows'], ['create', 'Create the table, then append'], ['truncate', 'Empty the table, then insert'],
          ['replace', 'Drop and recreate the table'], ['upsert', 'Update or insert by keys'],
        ]),
      },
      { key: 'keys', label: 'Key columns', kind: 'columns', show: (c) => c.mode === 'upsert' },
      {
        key: 'orderBy',
        label: 'Sort key (SofiaDB)',
        kind: 'columns',
        help: 'The columns a new SofiaDB/ClickHouse table is sorted by: the filters used most, first. Created not nullable.',
        show: (c) => ['create', 'replace'].includes(c.mode) || c.createIfMissing === true,
      },
      {
        key: 'partitionBy',
        label: 'Partition key (SofiaDB)',
        kind: 'text',
        placeholder: 'deployment, toYYYYMM(start_key)',
        help: 'One expression over the columns: a query filtered by it reads only its partitions.',
        show: (c) => ['create', 'replace'].includes(c.mode) || c.createIfMissing === true,
      },
      { key: 'batchSize', label: 'Rows per batch', kind: 'number', min: 1 },
    ],
    summary: (c) => (c.connection ? `${c.connection} · ${c.table || 'table?'} · ${c.mode}` : 'Choose a connection'),
  },
  // ---- streaming ----
  {
    type: 'stream.kafka',
    label: 'Kafka',
    description: 'Consume a Kafka topic.',
    category: 'streaming',
    icon: Radio,
    inputs: none,
    outputs: out,
    mode: 'streaming',
    defaults: () => ({ brokers: 'localhost:9092', topic: '', groupId: 'cube-pipelines', startFrom: 'latest', format: 'json', tls: false }),
    fields: [
      { key: 'brokers', label: 'Brokers', kind: 'text', placeholder: 'host1:9092,host2:9092', required: true },
      { key: 'topic', label: 'Topic', kind: 'text', required: true },
      { key: 'groupId', label: 'Consumer group', kind: 'text' },
      { key: 'startFrom', label: 'Start from', kind: 'select', options: labelled([['latest', 'New messages'], ['earliest', 'The beginning']]) },
      { key: 'format', label: 'Messages', kind: 'select', options: labelled([['json', 'JSON'], ['csv', 'CSV'], ['text', 'Text']]) },
      { key: 'tls', label: 'TLS', kind: 'boolean' },
    ],
    summary: (c) => (c.topic ? `${c.topic} @ ${short(c.brokers, 20)}` : 'Set the topic'),
  },
  {
    type: 'stream.websocket',
    label: 'WebSocket',
    description: 'Receive messages from a WebSocket (market data, IoT gateways…).',
    category: 'streaming',
    icon: Cable,
    inputs: none,
    outputs: out,
    mode: 'streaming',
    defaults: () => ({ url: 'wss://', subscribe: '', recordPath: '', format: 'json' }),
    fields: [
      { key: 'url', label: 'URL', kind: 'text', required: true },
      { key: 'subscribe', label: 'Message sent after connecting', kind: 'code', placeholder: '{"method":"SUBSCRIBE",…}' },
      { key: 'format', label: 'Messages', kind: 'select', options: labelled([['json', 'JSON'], ['text', 'Text']]) },
      { key: 'recordPath', label: 'Records at', kind: 'text', placeholder: 'data', show: (c) => c.format === 'json' },
    ],
    summary: (c) => short(String(c.url ?? '').replace(/^wss?:\/\//, ''), 30) || 'Set the URL',
  },
  {
    type: 'stream.http_poll',
    label: 'HTTP polling',
    description: 'Call an endpoint every few seconds.',
    category: 'streaming',
    icon: RefreshCw,
    inputs: none,
    outputs: out,
    mode: 'streaming',
    defaults: () => ({ url: '', intervalSeconds: 5, headers: [], recordPath: '' }),
    fields: [
      { key: 'url', label: 'URL', kind: 'text', required: true },
      { key: 'intervalSeconds', label: 'Every (seconds)', kind: 'number', min: 1 },
      headers,
      { key: 'recordPath', label: 'Records at', kind: 'text' },
    ],
    summary: (c) => `every ${c.intervalSeconds ?? 5}s · ${short(String(c.url ?? '').replace(/^https?:\/\//, ''), 22)}`,
  },
  {
    type: 'stream.generator',
    label: 'Event simulator',
    description: 'Synthetic events (sensors, clicks) at a given rate.',
    category: 'streaming',
    icon: Activity,
    inputs: none,
    outputs: out,
    mode: 'streaming',
    defaults: () => ({
      eventsPerSecond: 100,
      columns: [
        { name: 'sensor', kind: 'choice', values: 'A,B,C' },
        { name: 'temperature', kind: 'random_float', min: 15, max: 35 },
        { name: 'at', kind: 'timestamp' },
      ],
    }),
    fields: [{ key: 'eventsPerSecond', label: 'Events per second', kind: 'number', min: 1 }, generatorColumns],
    summary: (c) => `${c.eventsPerSecond ?? 0} events/s`,
  },
  {
    type: 'stream.window',
    label: 'Time window',
    description: 'Aggregate the events of each tumbling window.',
    category: 'streaming',
    icon: Timer,
    inputs: single,
    outputs: out,
    mode: 'streaming',
    defaults: () => ({ timeColumn: '', size: '10 seconds', groupBy: [], measures: [{ column: '', fn: 'count', as: 'events' }] }),
    fields: [
      { key: 'timeColumn', label: 'Time column', kind: 'column', help: 'Empty: the time the event arrived.' },
      { key: 'size', label: 'Window', kind: 'select', options: opt('1 second', '5 seconds', '10 seconds', '30 seconds', '1 minute', '5 minutes', '15 minutes', '1 hour') },
      { key: 'groupBy', label: 'Group by', kind: 'columns' },
      measures(),
    ],
    summary: (c) => `${c.size} · ${count(c.measures?.length, 'measure')}`,
  },
  {
    type: 'sink.kafka',
    label: 'Kafka producer',
    description: 'Publish each row as a message to a Kafka topic.',
    category: 'streaming',
    icon: Send,
    inputs: single,
    outputs: none,
    defaults: () => ({ brokers: 'localhost:9092', topic: '', format: 'json', tls: false }),
    fields: [
      { key: 'brokers', label: 'Brokers', kind: 'text', required: true },
      { key: 'topic', label: 'Topic', kind: 'text', required: true },
      { key: 'tls', label: 'TLS', kind: 'boolean' },
    ],
    summary: (c) => (c.topic ? `→ ${c.topic}` : 'Set the topic'),
  },
  {
    type: 'component.input',
    label: 'Component input',
    description: 'What flows into the custom component, on the port it names.',
    category: 'source',
    icon: LogIn,
    inputs: none,
    outputs: out,
    defaults: () => ({ port: 'in', sample: 'id,value\n1,a\n2,b' }),
    fields: [
      { key: 'port', label: 'Port', kind: 'text', required: true, help: 'The name of this input on the component.' },
      { key: 'sample', label: 'Sample rows (CSV)', kind: 'textarea', help: 'Used to preview while you build the component.' },
    ],
    summary: (c) => `port ${c.port || 'in'}`,
  },
  {
    type: 'component.output',
    label: 'Component output',
    description: 'What flows out of the custom component, on the port it names.',
    category: 'destination',
    icon: LogOut,
    inputs: single,
    outputs: none,
    defaults: () => ({ port: 'out' }),
    fields: [{ key: 'port', label: 'Port', kind: 'text', required: true, help: 'The name of this output on the component.' }],
    summary: (c) => `port ${c.port || 'out'}`,
  },
  {
    type: CONTAINER,
    label: 'Container',
    description: 'Drop components in it: they run as one step. Link its "done" to what runs after it.',
    category: 'control',
    icon: SquareDashed,
    inputs: none,
    outputs: none,
    defaults: () => ({ width: 420, height: 260 }),
    fields: [{ key: 'description', label: 'Note', kind: 'textarea' }],
    summary: () => 'runs as one step',
  },
  {
    type: 'notify.email',
    label: 'E-mail',
    description: "Send an e-mail: with the server's mail account, an SMTP server of yours or SendGrid.",
    category: 'notify',
    icon: Mail,
    inputs: none,
    outputs: none,
    defaults: () => ({ provider: 'server', to: '', when: 'success', subject: '', message: '' }),
    fields: [
      {
        key: 'provider',
        label: 'Send with',
        kind: 'select',
        options: labelled([['server', "The server's mail account"], ['smtp', 'My SMTP server'], ['sendgrid', 'SendGrid']]),
        help: "The server's account is configured by the administrator; its password is never shown.",
      },
      { key: 'to', label: 'To', kind: 'text', required: true, placeholder: 'ops@company.com, team@company.com' },
      ...notifyCommon(true),
      { key: 'host', label: 'SMTP server', kind: 'text', show: (c) => c.provider === 'smtp', placeholder: 'smtp.company.com' },
      { key: 'port', label: 'Port', kind: 'number', min: 1, max: 65535, show: (c) => c.provider === 'smtp' },
      { key: 'tls', label: 'Security', kind: 'select', options: labelled([['', 'By the port'], ['implicit', 'TLS (465)'], ['starttls', 'STARTTLS (587)'], ['none', 'None']]), show: (c) => c.provider === 'smtp' },
      { key: 'user', label: 'User', kind: 'text', show: (c) => c.provider === 'smtp' },
      { key: 'password', label: 'Password', kind: 'secret', show: (c) => c.provider === 'smtp' },
      { key: 'apiKey', label: 'API key', kind: 'secret', show: (c) => c.provider === 'sendgrid' },
      { key: 'from', label: 'From', kind: 'text', show: (c) => c.provider === 'smtp' || c.provider === 'sendgrid' },
    ],
    summary: (c) => `${whenLabel(c.when)} · ${c.to ? short(String(c.to), 24) : 'Set who receives it'}`,
  },
  {
    type: 'notify.sms',
    label: 'SMS',
    description: 'Send an SMS with Twilio.',
    category: 'notify',
    icon: Smartphone,
    inputs: none,
    outputs: none,
    defaults: () => ({ to: '', from: '', accountSid: '', authToken: '', when: 'failure', message: '' }),
    fields: [
      { key: 'to', label: 'To', kind: 'text', required: true, placeholder: '+5511999990000' },
      { key: 'from', label: 'From (Twilio number)', kind: 'text', required: true },
      { key: 'accountSid', label: 'Account SID', kind: 'text', required: true },
      { key: 'authToken', label: 'Auth token', kind: 'secret', required: true },
      ...notifyCommon(false),
    ],
    summary: (c) => `${whenLabel(c.when)} · ${c.to ? short(String(c.to), 24) : 'Set the number'}`,
  },
  {
    type: 'notify.teams',
    label: 'Microsoft Teams',
    description: 'Post a card to a Teams channel.',
    category: 'notify',
    icon: Users,
    inputs: none,
    outputs: none,
    defaults: () => ({ webhookUrl: '', format: 'workflow', when: 'always', subject: '', message: '' }),
    fields: [
      { key: 'webhookUrl', label: 'Webhook URL', kind: 'secret', required: true, help: 'Teams: the channel → Workflows → "Post to a channel when a webhook request is received".' },
      { key: 'format', label: 'Webhook kind', kind: 'select', options: labelled([['workflow', 'Workflows (Adaptive Card)'], ['connector', 'Incoming webhook (legacy)']]) },
      ...notifyCommon(true),
    ],
    summary: (c) => whenLabel(c.when),
  },
  {
    type: 'notify.slack',
    label: 'Slack',
    description: 'Post a message to a Slack channel.',
    category: 'notify',
    icon: Hash,
    inputs: none,
    outputs: none,
    defaults: () => ({ webhookUrl: '', when: 'always', subject: '', message: '' }),
    fields: [
      { key: 'webhookUrl', label: 'Webhook URL', kind: 'secret', required: true, help: 'Slack: an app with Incoming Webhooks, https://hooks.slack.com/...' },
      ...notifyCommon(true),
    ],
    summary: (c) => whenLabel(c.when),
  },
  {
    type: 'notify.discord',
    label: 'Discord',
    description: 'Post a message to a Discord channel.',
    category: 'notify',
    icon: MessageCircle,
    inputs: none,
    outputs: none,
    defaults: () => ({ webhookUrl: '', when: 'always', subject: '', message: '' }),
    fields: [{ key: 'webhookUrl', label: 'Webhook URL', kind: 'secret', required: true }, ...notifyCommon(true)],
    summary: (c) => whenLabel(c.when),
  },
  {
    type: 'notify.telegram',
    label: 'Telegram',
    description: 'Send a message with a Telegram bot.',
    category: 'notify',
    icon: SendHorizontal,
    inputs: none,
    outputs: none,
    defaults: () => ({ botToken: '', chatId: '', when: 'always', subject: '', message: '' }),
    fields: [
      { key: 'botToken', label: 'Bot token', kind: 'secret', required: true },
      { key: 'chatId', label: 'Chat id', kind: 'text', required: true },
      ...notifyCommon(true),
    ],
    summary: (c) => whenLabel(c.when),
  },
  {
    type: 'notify.webhook',
    label: 'Webhook',
    description: "Call any URL with the run's outcome (PagerDuty, Opsgenie, your API...).",
    category: 'notify',
    icon: Webhook,
    inputs: none,
    outputs: none,
    defaults: () => ({ url: '', method: 'POST', headers: [], body: '', when: 'always' }),
    fields: [
      { key: 'url', label: 'URL', kind: 'text', required: true },
      { key: 'method', label: 'Method', kind: 'select', options: opt('POST', 'PUT') },
      headers,
      { key: 'body', label: 'Body (JSON)', kind: 'code', help: 'Empty: the run as JSON. Placeholders: {pipeline} {status} {error} {rowsWritten}...' },
      { key: 'when', label: 'Send', kind: 'select', options: WHEN },
    ],
    summary: (c) => `${whenLabel(c.when)} · ${short(String(c.url ?? '').replace(/^https?:\/\//, ''), 22)}`,
  },
];

export const COMPONENT_LIST: readonly ComponentSpec[] = COMPONENTS;

export const COMPONENT_TYPES: Record<string, ComponentSpec> = Object.fromEntries(COMPONENTS.map((c) => [c.type, c]));

// The custom components of the workspace (`custom.<id>`), as the server
// lists them; registered when the editor loads them.
let customSpecs: ComponentSpec[] = [];

export type CustomComponentInfo = {
  id: string;
  type: string;
  name: string;
  description: string;
  mode: PipelineMode;
  inputs: string[];
  outputs: string[];
  parameters: { name: string; default: string; description?: string }[];
  nodes?: number;
  version?: number;
  updatedAt?: string;
};

export function customSpec(c: CustomComponentInfo): ComponentSpec {
  return {
    type: c.type,
    label: c.name,
    description: c.description || `${c.inputs.length} in, ${c.outputs.length} out`,
    category: 'custom',
    icon: Puzzle,
    inputs: () => c.inputs,
    outputs: () => c.outputs,
    defaults: () => ({ params: Object.fromEntries(c.parameters.map((p) => [p.name, p.default])) }),
    fields: c.parameters.map((p) => ({ key: `params.${p.name}`, label: p.name, kind: 'text', help: p.description, placeholder: p.default })),
    summary: () => `${c.inputs.length} in · ${c.outputs.length} out`,
  };
}

/** Registers the workspace's custom components (replacing the last list). */
export function setCustomComponents(list: CustomComponentInfo[]) {
  customSpecs.forEach((c) => delete COMPONENT_TYPES[c.type]);
  customSpecs = list.map(customSpec);
  customSpecs.forEach((c) => {
    COMPONENT_TYPES[c.type] = c;
  });
}

export const componentOf = (type: string): ComponentSpec | undefined => COMPONENT_TYPES[type];

/** The components offered in the palette for `mode` (`component`: the
 *  definition of a custom component, which also takes its inputs and outputs). */
export function paletteFor(mode: PipelineMode, kind: 'pipeline' | 'component' = 'pipeline', self?: string): ComponentSpec[] {
  return [...customSpecs, ...COMPONENTS].filter((c) => (!c.mode || c.mode === mode)
    && (kind === 'component' || !c.type.startsWith('component.'))
    && c.type !== `custom.${self}`);
}

const ROWLESS: Category[] = ['control', 'notify'];

/** Destinations are sinks: they write and end a branch. */
export const isSink = (type: string) => {
  const c = componentOf(type);
  return !!c && !ROWLESS.includes(c.category) && c.outputs({}).length === 0;
};
export const isSource = (type: string) => {
  const c = componentOf(type);
  return !!c && !ROWLESS.includes(c.category) && c.inputs({}).length === 0;
};
/** A container or a notification: no rows in or out, only order. */
export const isRowless = (type: string) => ROWLESS.includes(componentOf(type)?.category as Category);
