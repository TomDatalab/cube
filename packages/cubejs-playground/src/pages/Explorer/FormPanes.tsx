// The form designer's panes, in the style of the dashboard's: Components (the palette, then the
// selected item's properties) and Data (the connection, its tables and their columns).

import { ReactNode, useState } from 'react';
import {
  AlignLeft, Calendar, CalendarClock, CheckSquare, ChevronDown, CircleDot, Clock, Database, Eye, EyeOff, GripVertical, Hash, Heading,
  Image as ImageIcon, Key, KeyRound, Link, ListChecks, Lock, Mail, Minus, MousePointerClick, Palette, Phone, Search, SeparatorHorizontal,
  SlidersHorizontal, Star, Table2, TextCursorInput, ToggleRight, Type, Shapes, Trash2, Plus,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { notify, SimpleSelect, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import { readImage } from './elements';
import {
  AFTER_ACTIONS, ALIGNS, BUTTON_ACTIONS, BUTTON_VARIANTS, ConnectionSummary, ConnectionTables, FormContent, FormItem, FormItemKind, hasChoices,
  IMAGE_FITS, isInput, PALETTE, TableColumn, textColumns,
} from './forms';
import { PaneHeader, Section } from './Panes';

// A palette entry or a column being dragged onto the canvas.
export const FORM_KIND_DRAG = 'application/x-cube-form-kind';
export const FORM_COLUMN_DRAG = 'application/x-cube-form-column';

export const KIND_ICONS: Record<FormItemKind, ReactNode> = {
  text: <TextCursorInput />,
  textarea: <AlignLeft />,
  number: <Hash />,
  email: <Mail />,
  phone: <Phone />,
  url: <Link />,
  password: <Lock />,
  date: <Calendar />,
  datetime: <CalendarClock />,
  time: <Clock />,
  color: <Palette />,
  hidden: <EyeOff />,
  checkbox: <CheckSquare />,
  toggle: <ToggleRight />,
  select: <ChevronDown />,
  multiselect: <ListChecks />,
  radio: <CircleDot />,
  rating: <Star />,
  slider: <SlidersHorizontal />,
  heading: <Heading />,
  paragraph: <Type />,
  image: <ImageIcon />,
  divider: <SeparatorHorizontal />,
  spacer: <Minus />,
  table: <Table2 />,
  search: <Search />,
  button: <MousePointerClick />,
};

/** The input kind a column's database type suggests. */
export function kindForColumn(column: TableColumn): FormItemKind {
  const t = column.type.toLowerCase();
  if (/bool|bit\b|tinyint\(1\)/.test(t)) return 'checkbox';
  if (/timestamp|datetime/.test(t)) return 'datetime';
  if (/^date$|\bdate\b/.test(t)) return 'date';
  if (/^time/.test(t)) return 'time';
  if (/int|numeric|decimal|real|double|float|number|money/.test(t)) return 'number';
  if (/clob|longtext|mediumtext|ntext|^long/.test(t)) return 'textarea';
  if (/mail/.test(column.name.toLowerCase())) return 'email';
  return 'text';
}

const GROUPS = ['Inputs', 'Choices', 'Layout', 'Data', 'Actions'] as const;

// ---- Small controls ----

function Row({ label, children, hint }: { label: string; children: ReactNode; hint?: string }) {
  return (
    <div className="tw:mb-2 tw:flex tw:flex-col tw:gap-1">
      <Label className="tw:text-xs tw:text-foreground/80">{label}</Label>
      {children}
      {hint ? <p className="tw:m-0 tw:text-[11px] tw:text-muted-foreground">{hint}</p> : null}
    </div>
  );
}

function TextField({ value, onChange, placeholder, label, testid }: { value?: string; onChange: (v: string | undefined) => void; placeholder?: string; label: string; testid?: string }) {
  return (
    <Input
      className="tw:h-8"
      aria-label={label}
      data-testid={testid}
      value={value ?? ''}
      placeholder={placeholder}
      onChange={(e) => onChange(e.target.value === '' ? undefined : e.target.value)}
    />
  );
}

function NumberField({ value, onChange, label }: { value?: number; onChange: (v: number | undefined) => void; label: string }) {
  return (
    <Input
      className="tw:h-8"
      type="number"
      aria-label={label}
      value={value === undefined ? '' : String(value)}
      onChange={(e) => onChange(e.target.value === '' || !Number.isFinite(Number(e.target.value)) ? undefined : Number(e.target.value))}
    />
  );
}

function Toggle({ checked, onChange, label }: { checked?: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <label className="tw:mb-2 tw:flex tw:items-center tw:justify-between tw:gap-2 tw:text-xs">
      {label}
      <Switch checked={Boolean(checked)} onCheckedChange={onChange} aria-label={label} />
    </label>
  );
}

/** Columns picked from a table (in the table's order). */
function ColumnPicker({
  columns, value, onChange, label,
}: { columns: TableColumn[]; value?: string[]; onChange: (v: string[]) => void; label: string }) {
  const picked = value ?? [];
  if (!columns.length) return <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">Choose the table first.</p>;
  return (
    <div className="tw:max-h-40 tw:overflow-auto tw:rounded tw:border tw:border-border tw:p-1" role="group" aria-label={label}>
      {columns.map((c) => (
        <label key={c.name} className="tw:flex tw:items-center tw:gap-1.5 tw:px-1 tw:py-0.5 tw:text-xs">
          <Checkbox
            checked={picked.includes(c.name)}
            aria-label={c.name}
            onCheckedChange={(on) => onChange(on
              ? columns.map((x) => x.name).filter((n) => n === c.name || picked.includes(n))
              : picked.filter((p) => p !== c.name))}
          />
          {c.primaryKey ? <Key className="tw:size-3 tw:text-amber-500" /> : null}
          <span className="tw:truncate">{c.name}</span>
          <span className="tw:ml-auto tw:text-[10px] tw:text-muted-foreground">{c.type}</span>
        </label>
      ))}
    </div>
  );
}

// ---- The Components pane ----

type ComponentsProps = {
  content: FormContent;
  item: FormItem | null;
  tables: ConnectionTables | null;
  onAdd: (kind: FormItemKind) => void;
  onChange: (item: FormItem) => void;
  onRemove: (id: string) => void;
  onClose: () => void;
};

export function ComponentsPane({
  content, item, tables, onAdd, onChange, onRemove, onClose,
}: ComponentsProps) {
  return (
    <section className="tw:flex tw:w-[288px] tw:flex-none tw:flex-col tw:border-l tw:border-border tw:bg-card" aria-label="Components" data-testid="pane-components">
      <PaneHeader icon={<Shapes />} title="Components" onClose={onClose} />
      <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto">
        <div className="tw:border-b tw:border-border tw:p-2" role="listbox" aria-label="Form components">
          {GROUPS.map((g) => (
            <div key={g} className="tw:mb-1.5">
              <div className="tw:px-1 tw:pb-1 tw:text-[11px] tw:font-semibold tw:uppercase tw:tracking-wide tw:text-foreground/60">{g}</div>
              <div className="tw:grid tw:grid-cols-6 tw:gap-1">
                {PALETTE.filter((p) => p.group === g).map((p) => (
                  <button
                    key={p.kind}
                    type="button"
                    role="option"
                    aria-selected={item?.kind === p.kind}
                    title={`${p.label} (drag onto the form, or click to add)`}
                    aria-label={p.label}
                    draggable
                    onDragStart={(e) => {
                      e.dataTransfer.setData(FORM_KIND_DRAG, p.kind);
                      e.dataTransfer.setData('text/plain', p.kind);
                      (window as any).__formDragSize = p.size;
                    }}
                    onClick={() => onAdd(p.kind)}
                    data-testid={`palette-${p.kind}`}
                    className="tw:flex tw:aspect-square tw:cursor-pointer tw:items-center tw:justify-center tw:rounded tw:border tw:border-transparent tw:text-primary/80 tw:transition-colors tw:hover:border-border tw:hover:bg-accent tw:hover:text-primary tw:[&_svg]:size-[18px]"
                  >
                    {KIND_ICONS[p.kind]}
                  </button>
                ))}
              </div>
            </div>
          ))}
        </div>
        {item ? (
          <Properties content={content} item={item} tables={tables} onChange={onChange} onRemove={onRemove} />
        ) : (
          <p className="tw:m-0 tw:p-3 tw:text-xs tw:text-muted-foreground">
            Select an item on the form to edit it. Drag a column from the Data pane to add a field already mapped to it.
          </p>
        )}
      </div>
    </section>
  );
}

function TableSelect({ tables, value, onChange, label }: { tables: ConnectionTables | null; value?: string; onChange: (v: string | undefined) => void; label: string }) {
  return (
    <SimpleSelect
      size="sm"
      value={value}
      onChange={onChange}
      allowClear
      placeholder={tables ? 'Choose a table' : 'Choose the connection first'}
      disabled={!tables}
      options={(tables?.tables ?? []).map((t) => ({ value: t.name, label: t.name }))}
      id={`table-${label}`}
    />
  );
}

function ChoicesEditor({ item, onChange, tables }: { item: FormItem; onChange: (i: FormItem) => void; tables: ConnectionTables | null }) {
  const fromTable = Boolean(item.optionsFrom);
  const columns = tables?.tables.find((t) => t.name === item.optionsFrom?.table)?.columns ?? [];
  return (
    <Section title="Options">
      <Toggle
        label="From a table of the connection"
        checked={fromTable}
        onChange={(on) => onChange(on ? { ...item, optionsFrom: { table: '', column: '' } } : { ...item, optionsFrom: undefined })}
      />
      {fromTable ? (
        <>
          <Row label="Table">
            <TableSelect tables={tables} label="options" value={item.optionsFrom?.table || undefined} onChange={(t) => onChange({ ...item, optionsFrom: { table: t ?? '', column: '' } })} />
          </Row>
          <Row label="Value column">
            <SimpleSelect size="sm" value={item.optionsFrom?.column || undefined} options={columns.map((c) => ({ value: c.name, label: c.name }))} onChange={(c) => onChange({ ...item, optionsFrom: { ...item.optionsFrom!, column: c ?? '' } })} placeholder="Column" />
          </Row>
          <Row label="Label column" hint="Optional: what people see (the value is what is stored).">
            <SimpleSelect size="sm" allowClear value={item.optionsFrom?.labelColumn} options={columns.map((c) => ({ value: c.name, label: c.name }))} onChange={(c) => onChange({ ...item, optionsFrom: { ...item.optionsFrom!, labelColumn: c } })} placeholder="Same as the value" />
          </Row>
        </>
      ) : (
        <div className="tw:flex tw:flex-col tw:gap-1">
          {(item.options ?? []).map((o, i) => (
            <div key={i} className="tw:flex tw:items-center tw:gap-1">
              <Input className="tw:h-7 tw:text-xs" aria-label={`Option ${i + 1} label`} value={o.label} placeholder="Label" onChange={(e) => onChange({ ...item, options: item.options!.map((x, j) => (j === i ? { ...x, label: e.target.value } : x)) })} />
              <Input className="tw:h-7 tw:w-20 tw:text-xs" aria-label={`Option ${i + 1} value`} value={o.value} placeholder="Value" onChange={(e) => onChange({ ...item, options: item.options!.map((x, j) => (j === i ? { ...x, value: e.target.value } : x)) })} />
              <Button variant="ghost" size="icon-xs" aria-label="Remove option" onClick={() => onChange({ ...item, options: item.options!.filter((_, j) => j !== i) })}><Trash2 /></Button>
            </div>
          ))}
          <Button
            variant="outline"
            size="xs"
            onClick={() => {
              const n = (item.options?.length ?? 0) + 1;
              onChange({ ...item, options: [...(item.options ?? []), { value: `option${n}`, label: `Option ${n}` }] });
            }}
          >
            <Plus />
            Add option
          </Button>
        </div>
      )}
    </Section>
  );
}

function Properties({
  content, item, tables, onChange, onRemove,
}: { content: FormContent; item: FormItem; tables: ConnectionTables | null; onChange: (i: FormItem) => void; onRemove: (id: string) => void }) {
  const set = (patch: Partial<FormItem>) => onChange({ ...item, ...patch });
  const columnsOf = (table?: string) => tables?.tables.find((t) => t.name === table)?.columns ?? [];
  const allColumns = (tables?.tables ?? []).flatMap((t) => t.columns.map((c) => ({ table: t.name, column: c })));
  const tableItems = content.items.filter((i) => i.kind === 'table');
  const entry = PALETTE.find((p) => p.kind === item.kind);
  const action = item.action;

  return (
    <div data-testid="item-properties">
      <div className="tw:flex tw:items-center tw:gap-2 tw:border-b tw:border-border tw:px-3 tw:py-2">
        <span className="tw:text-primary tw:[&_svg]:size-4">{KIND_ICONS[item.kind]}</span>
        <span className="tw:text-sm tw:font-medium">{entry?.label ?? item.kind}</span>
        <code className="tw:ml-auto tw:text-[11px] tw:text-muted-foreground">{item.id}</code>
        <Button variant="ghost" size="icon-xs" aria-label="Remove item" title="Remove" onClick={() => onRemove(item.id)}><Trash2 /></Button>
      </div>

      {isInput(item.kind) ? (
        <>
          <Section title="Field">
            <Row label="Label"><TextField label="Label" testid="prop-label" value={item.label} onChange={(v) => set({ label: v })} /></Row>
            <Row label="Column" hint="The column the value is stored in (of the button's table).">
              <SimpleSelect
                size="sm"
                allowClear
                value={item.column ? `${item.table ?? ''}\u0000${item.column}` : undefined}
                placeholder={tables ? 'Choose a column' : 'Choose the connection first'}
                disabled={!tables}
                options={allColumns.map(({ table, column }) => ({ value: `${table}\u0000${column.name}`, label: column.name, group: table }))}
                onChange={(v) => {
                  if (!v) {
                    set({ column: undefined, table: undefined });
                    return;
                  }
                  const [table, column] = v.split('\u0000');
                  set({ column, table });
                }}
              />
            </Row>
            {item.kind !== 'hidden' && item.kind !== 'checkbox' && item.kind !== 'toggle' ? (
              <Row label="Placeholder"><TextField label="Placeholder" value={item.placeholder} onChange={(v) => set({ placeholder: v })} /></Row>
            ) : null}
            <Row label={item.kind === 'hidden' ? 'Value' : 'Default value'} hint={item.kind === 'checkbox' || item.kind === 'toggle' ? 'true or false' : undefined}>
              <TextField label="Default value" value={item.defaultValue} onChange={(v) => set({ defaultValue: v })} />
            </Row>
            <Row label="Help text"><TextField label="Help text" value={item.help} onChange={(v) => set({ help: v })} /></Row>
          </Section>
          <Section title="Validation" defaultOpen={false}>
            <Toggle label="Required" checked={item.required} onChange={(v) => set({ required: v })} />
            <Toggle label="Read only" checked={item.readOnly} onChange={(v) => set({ readOnly: v })} />
            {['number', 'slider', 'rating'].includes(item.kind) ? (
              <div className="tw:grid tw:grid-cols-3 tw:gap-1">
                <Row label="Min"><NumberField label="Min" value={item.min} onChange={(v) => set({ min: v })} /></Row>
                <Row label="Max"><NumberField label="Max" value={item.max} onChange={(v) => set({ max: v })} /></Row>
                <Row label="Step"><NumberField label="Step" value={item.step} onChange={(v) => set({ step: v })} /></Row>
              </div>
            ) : null}
            {['text', 'textarea', 'email', 'phone', 'url', 'password'].includes(item.kind) ? (
              <>
                <Row label="Max length"><NumberField label="Max length" value={item.maxLength} onChange={(v) => set({ maxLength: v })} /></Row>
                <Row label="Pattern" hint="A regular expression the whole value must match, e.g. [0-9]{5}-[0-9]{3}">
                  <TextField label="Pattern" value={item.pattern} onChange={(v) => set({ pattern: v })} />
                </Row>
              </>
            ) : null}
          </Section>
          {hasChoices(item.kind) ? <ChoicesEditor item={item} onChange={onChange} tables={tables} /> : null}
        </>
      ) : null}

      {item.kind === 'heading' || item.kind === 'paragraph' ? (
        <Section title="Text">
          <Row label="Text">
            {item.kind === 'paragraph'
              ? <Textarea aria-label="Text" className="tw:min-h-20 tw:text-xs" value={item.text ?? ''} onChange={(e) => set({ text: e.target.value })} />
              : <TextField label="Text" value={item.text} onChange={(v) => set({ text: v })} />}
          </Row>
          {item.kind === 'heading' ? (
            <Row label="Size">
              <SimpleSelect size="sm" value={String(item.level ?? 1)} options={[{ value: '1', label: 'Large' }, { value: '2', label: 'Medium' }, { value: '3', label: 'Small' }]} onChange={(v) => set({ level: Number(v ?? 1) as 1 | 2 | 3 })} />
            </Row>
          ) : null}
          <Row label="Alignment">
            <SimpleSelect size="sm" value={item.align ?? 'left'} options={ALIGNS.map((a) => ({ value: a, label: a }))} onChange={(v) => set({ align: (v ?? 'left') as FormItem['align'] })} />
          </Row>
        </Section>
      ) : null}

      {item.kind === 'image' ? (
        <Section title="Image">
          <Row label="File" hint="PNG, JPEG, GIF, WebP or SVG up to 2 MB, kept in the form (and its XML).">
            <Input
              type="file"
              accept="image/png,image/jpeg,image/gif,image/webp,image/svg+xml"
              aria-label="Image file"
              className="tw:h-8 tw:text-xs"
              onChange={async (e) => {
                const file = e.target.files?.[0];
                if (!file) return;
                try {
                  const img = await readImage(file);
                  set({ src: img.src, alt: item.alt || file.name.replace(/\.[^.]+$/, '') });
                } catch (err: any) {
                  notify.error(err?.message || 'Could not read the image');
                }
              }}
            />
          </Row>
          <Row label="Description (alt)"><TextField label="Alt text" value={item.alt} onChange={(v) => set({ alt: v })} /></Row>
          <Row label="Fit">
            <SimpleSelect size="sm" value={item.fit ?? 'contain'} options={IMAGE_FITS.map((f) => ({ value: f, label: f }))} onChange={(v) => set({ fit: (v ?? 'contain') as FormItem['fit'] })} />
          </Row>
        </Section>
      ) : null}

      {item.kind === 'table' ? (
        <Section title="Data table">
          <Row label="Title"><TextField label="Title" value={item.label} onChange={(v) => set({ label: v })} /></Row>
          <Row label="Table">
            <TableSelect
              tables={tables}
              label="table"
              value={item.table}
              onChange={(t) => {
                const cols = columnsOf(t);
                set({
                  table: t,
                  columns: cols.slice(0, 8).map((c) => c.name),
                  key: cols.filter((c) => c.primaryKey).map((c) => c.name),
                  searchColumns: textColumns(cols),
                });
              }}
            />
          </Row>
          <Row label="Columns shown"><ColumnPicker label="Columns shown" columns={columnsOf(item.table)} value={item.columns} onChange={(v) => set({ columns: v })} /></Row>
          <Row label="Key columns" hint="Find the row to delete (usually the primary key)."><ColumnPicker label="Key columns" columns={columnsOf(item.table)} value={item.key} onChange={(v) => set({ key: v })} /></Row>
          <Row label="Searched columns" hint="What a Search item matches its text against."><ColumnPicker label="Searched columns" columns={columnsOf(item.table)} value={item.searchColumns} onChange={(v) => set({ searchColumns: v })} /></Row>
          <Toggle label="Delete rows (asks first)" checked={item.allowDelete} onChange={(v) => set({ allowDelete: v })} />
          <Toggle label="A click on a row fills the fields" checked={item.pickRow} onChange={(v) => set({ pickRow: v })} />
          <Row label="Rows per page"><NumberField label="Rows per page" value={item.pageSize} onChange={(v) => set({ pageSize: v })} /></Row>
        </Section>
      ) : null}

      {item.kind === 'search' ? (
        <Section title="Search">
          <Row label="Label"><TextField label="Label" value={item.label} onChange={(v) => set({ label: v })} /></Row>
          <Row label="Searches the table">
            <SimpleSelect
              size="sm"
              value={item.target}
              placeholder={tableItems.length ? 'Choose a data table' : 'Add a data table first'}
              disabled={!tableItems.length}
              options={tableItems.map((t) => ({ value: t.id, label: `${t.label || t.id} (${t.table ?? 'no table'})` }))}
              onChange={(v) => set({ target: v })}
            />
          </Row>
          <Row label="Placeholder"><TextField label="Placeholder" value={item.placeholder} onChange={(v) => set({ placeholder: v })} /></Row>
          <Row label="Button text"><TextField label="Button text" value={item.buttonLabel} onChange={(v) => set({ buttonLabel: v })} /></Row>
        </Section>
      ) : null}

      {item.kind === 'button' && action ? (
        <Section title="Button">
          <Row label="Text"><TextField label="Button text" testid="prop-label" value={item.label} onChange={(v) => set({ label: v })} /></Row>
          <Row label="Style">
            <SimpleSelect size="sm" value={item.variant ?? 'default'} options={BUTTON_VARIANTS.map((v) => ({ value: v, label: v }))} onChange={(v) => set({ variant: (v ?? 'default') as FormItem['variant'] })} />
          </Row>
          <Row label="Action">
            <SimpleSelect
              size="sm"
              value={action.kind}
              options={BUTTON_ACTIONS.map((k) => ({
                value: k,
                label: {
                  insert: 'Send to the database (insert)', update: 'Update the row', delete: 'Delete the row', clear: 'Clear the fields', refresh: 'Reload the tables', url: 'Open a link',
                }[k],
              }))}
              onChange={(v) => set({ action: { ...action, kind: (v ?? 'insert') as typeof action.kind } })}
            />
          </Row>
          {['insert', 'update', 'delete'].includes(action.kind) ? (
            <>
              <Row label="Table">
                <TableSelect
                  tables={tables}
                  label="action"
                  value={action.table}
                  onChange={(t) => set({ action: { ...action, table: t, key: columnsOf(t).filter((c) => c.primaryKey).map((c) => c.name) } })}
                />
              </Row>
              {action.kind !== 'insert' ? (
                <Row label="Key columns" hint="The fields mapped to these columns find the row (pick it in a data table).">
                  <ColumnPicker label="Key columns" columns={columnsOf(action.table)} value={action.key} onChange={(v) => set({ action: { ...action, key: v } })} />
                </Row>
              ) : null}
              <Row label="Afterwards">
                <SimpleSelect
                  size="sm"
                  value={action.then ?? 'none'}
                  options={AFTER_ACTIONS.map((a) => ({
                    value: a, label: { none: 'Nothing', clear: 'Clear the fields', refresh: 'Reload the tables', clearAndRefresh: 'Clear and reload' }[a],
                  }))}
                  onChange={(v) => set({ action: { ...action, then: (v ?? 'none') as typeof action.then } })}
                />
              </Row>
              <Row label="Message on success"><TextField label="Message on success" value={action.successMessage} placeholder={content.settings.successMessage} onChange={(v) => set({ action: { ...action, successMessage: v } })} /></Row>
              <Row label="Ask before" hint="A question to confirm first (empty: none)."><TextField label="Confirmation" value={action.confirm} onChange={(v) => set({ action: { ...action, confirm: v } })} /></Row>
              {tables && !tables.writable ? <p className="tw:m-0 tw:text-xs tw:text-destructive">{`${tables.type} connections only read: this action will be refused.`}</p> : null}
            </>
          ) : null}
          {action.kind === 'url' ? (
            <Row label="URL"><TextField label="URL" value={action.url} placeholder="https://" onChange={(v) => set({ action: { ...action, url: v } })} /></Row>
          ) : null}
          {action.kind === 'refresh' || ['insert', 'update', 'delete'].includes(action.kind) ? (
            <Row label="Tables reloaded" hint="None chosen: all of them.">
              <div className="tw:flex tw:flex-col tw:gap-0.5">
                {tableItems.map((t) => (
                  <label key={t.id} className="tw:flex tw:items-center tw:gap-1.5 tw:text-xs">
                    <Checkbox
                      checked={(action.targets ?? []).includes(t.id)}
                      onCheckedChange={(on) => set({ action: { ...action, targets: on ? [...(action.targets ?? []), t.id] : (action.targets ?? []).filter((x) => x !== t.id) } })}
                    />
                    {t.label || t.id}
                  </label>
                ))}
              </div>
            </Row>
          ) : null}
        </Section>
      ) : null}
    </div>
  );
}

// ---- The Data pane ----

export function FormDataPane({
  connections, connection, tables, loading, error, readOnly, onConnection, onAddTable, onAddColumn, onClose,
}: {
  connections: ConnectionSummary[] | null;
  connection: string | null;
  tables: ConnectionTables | null;
  loading: boolean;
  error: string | null;
  readOnly: boolean;
  onConnection: (name: string | null) => void;
  onAddTable: (table: string) => void;
  onAddColumn: (table: string, column: TableColumn) => void;
  onClose: () => void;
}) {
  const [search, setSearch] = useState('');
  const [open, setOpen] = useState<string | null>(null);
  const term = search.trim().toLowerCase();
  const shown = (tables?.tables ?? []).filter((t) => !term || t.name.toLowerCase().includes(term) || t.columns.some((c) => c.name.toLowerCase().includes(term)));
  return (
    <section className="tw:flex tw:w-[260px] tw:flex-none tw:flex-col tw:border-l tw:border-border tw:bg-card" aria-label="Data" data-testid="pane-form-data">
      <PaneHeader icon={<Database />} title="Data" onClose={onClose} />
      <div className="tw:flex tw:flex-col tw:gap-2 tw:border-b tw:border-border tw:p-2">
        <SimpleSelect
          size="sm"
          id="form-connection"
          value={connection ?? undefined}
          disabled={readOnly}
          loading={!connections}
          placeholder={connections && !connections.length ? 'No connection is released to this workspace' : 'Choose a connection'}
          options={(connections ?? []).map((c) => ({ value: c.name, label: `${c.name} (${c.type})` }))}
          onChange={(v) => onConnection(v ?? null)}
        />
        <Input className="tw:h-8" placeholder="Search tables and columns" aria-label="Search tables and columns" value={search} onChange={(e) => setSearch(e.target.value)} />
      </div>
      <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto tw:p-1">
        {loading ? <div className="tw:flex tw:justify-center tw:p-4"><Spinner /></div> : null}
        {error ? <p className="tw:m-0 tw:p-2 tw:text-xs tw:text-destructive">{error}</p> : null}
        {!connection && !loading ? <p className="tw:m-0 tw:p-2 tw:text-xs tw:text-muted-foreground">The form reads and writes the tables of one connection released to this workspace.</p> : null}
        {tables && !tables.writable ? <p className="tw:m-0 tw:p-2 tw:text-xs tw:text-amber-600">{`${tables.type}: forms read this connection but do not write to it.`}</p> : null}
        {shown.map((t) => {
          const expanded = open === t.name || Boolean(term);
          return (
            <div key={t.name}>
              <div className="tw:group tw:flex tw:items-center tw:gap-1 tw:rounded tw:px-1 tw:py-0.5 tw:text-sm tw:hover:bg-accent">
                <button type="button" className="tw:flex tw:min-w-0 tw:flex-1 tw:cursor-pointer tw:items-center tw:gap-1 tw:border-0 tw:bg-transparent tw:p-0 tw:text-left" onClick={() => setOpen(expanded && !term ? null : t.name)} aria-expanded={expanded}>
                  <ChevronDown className={cn('tw:size-3 tw:shrink-0 tw:transition-transform', !expanded && 'tw:-rotate-90')} />
                  <Table2 className="tw:size-3.5 tw:shrink-0 tw:text-primary" />
                  <span className="tw:truncate" title={t.name}>{t.name}</span>
                </button>
                {readOnly ? null : (
                  <Button variant="ghost" size="icon-xs" title="Add a data table of it" aria-label={`Add a data table of ${t.name}`} className="tw:opacity-0 tw:group-hover:opacity-100" onClick={() => onAddTable(t.name)}>
                    <Plus />
                  </Button>
                )}
              </div>
              {expanded ? t.columns.filter((c) => !term || c.name.toLowerCase().includes(term) || t.name.toLowerCase().includes(term)).map((c) => (
                <div
                  key={c.name}
                  draggable={!readOnly}
                  onDragStart={(e) => {
                    e.dataTransfer.setData(FORM_COLUMN_DRAG, JSON.stringify({ table: t.name, column: c }));
                    e.dataTransfer.setData('text/plain', c.name);
                    (window as any).__formDragSize = { w: 6, h: 2 };
                  }}
                  onDoubleClick={() => !readOnly && onAddColumn(t.name, c)}
                  title="Drag onto the form (or double-click) to add a field mapped to it"
                  className="tw:group tw:ml-4 tw:flex tw:cursor-grab tw:items-center tw:gap-1.5 tw:rounded tw:px-1 tw:py-0.5 tw:text-xs tw:hover:bg-accent"
                  data-testid={`column-${t.name}-${c.name}`}
                >
                  <GripVertical className="tw:size-3 tw:text-muted-foreground/50" />
                  {c.primaryKey ? <KeyRound className="tw:size-3 tw:text-amber-500" /> : <span className="tw:inline-flex tw:text-foreground/70 tw:[&_svg]:size-3">{KIND_ICONS[kindForColumn(c)]}</span>}
                  <span className="tw:truncate">{c.name}</span>
                  <span className="tw:ml-auto tw:text-[10px] tw:text-muted-foreground">{c.type}</span>
                </div>
              )) : null}
            </div>
          );
        })}
      </div>
      <div className="tw:flex tw:items-center tw:gap-1 tw:border-t tw:border-border tw:px-2 tw:py-1.5 tw:text-[11px] tw:text-muted-foreground">
        <Eye className="tw:size-3" />
        Filling the form runs on the saved version.
      </div>
    </section>
  );
}
