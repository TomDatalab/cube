// One field of a component's form, from its spec in the catalog: text,
// numbers, switches, choices, columns of the input (from its preview),
// connections, Storage files and folders, and lists of rows.

import {
  createContext, useContext, useId, useMemo, useState,
} from 'react';
import {
  Check, ChevronsUpDown, Plus, RefreshCw, Table2, X,
} from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import {
  Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList,
} from '@/components/ui/command';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { SimpleSelect, Spinner, TagsInput } from '@/components/kit';
import { cn } from '@/lib/utils';

import type { FieldSpec } from '../catalog';
import { getPath, setPath } from '../graph';

export type TableChoice = {
  // schema.table, as the connection names it
  name: string;
  // how many of its columns the user may read
  columns: number;
  // false: no cube reads it
  modeled: boolean;
  // why nothing of it may be read
  unavailable?: string;
};

export type TableList = { loading: boolean; tables: TableChoice[]; error?: string };

export type FormSources = {
  // The columns reaching `port` of the node being edited; null while unknown.
  columns: (port: string) => string[] | null;
  connections: string[];
  // Storage folder paths (`public/raw`) and the files known in them.
  folders: string[];
  files: string[];
  // Asks for the files of the Storage (when a file field opens).
  loadFiles: () => void;
  // The tables of each connection, once asked for with loadTables.
  tables?: Record<string, TableList>;
  loadTables?: (connection: string, again?: boolean) => void;
};

export const FormSourcesContext = createContext<FormSources>({
  columns: () => null, connections: [], folders: [], files: [], loadFiles: () => undefined,
});

/** A default row for a list: its selects take their first option. */
function blankItem(fields: FieldSpec[]): Record<string, any> {
  const row: Record<string, any> = {};
  fields.forEach((f) => {
    if (f.kind === 'select') {
      row[f.key] = f.options[0]?.value ?? '';
    } else if (f.kind === 'boolean') {
      row[f.key] = f.key === 'keep';
    } else if (f.kind === 'number') {
      row[f.key] = null;
    } else if (f.kind === 'columns' || f.kind === 'strings' || f.kind === 'list') {
      row[f.key] = [];
    } else {
      row[f.key] = '';
    }
  });
  return row;
}

function ColumnInput({
  id, value, onChange, port, placeholder,
}: { id: string; value: string; onChange: (v: string) => void; port?: string; placeholder?: string }) {
  const sources = useContext(FormSourcesContext);
  const columns = sources.columns(port ?? 'in');
  const listId = `${id}-columns`;
  return (
    <>
      <Input
        id={id}
        list={listId}
        value={value ?? ''}
        placeholder={placeholder ?? (columns ? 'Choose or type a column' : 'Column name')}
        onChange={(e) => onChange(e.target.value)}
        autoComplete="off"
      />
      <datalist id={listId}>
        {(columns ?? []).map((c) => <option key={c} value={c} />)}
      </datalist>
    </>
  );
}

function ColumnsInput({
  id, value, onChange, port,
}: { id: string; value: string[]; onChange: (v: string[]) => void; port?: string }) {
  const sources = useContext(FormSourcesContext);
  const columns = sources.columns(port ?? 'in');
  const chosen = value ?? [];
  if (!columns) {
    return <TagsInput id={id} value={chosen} onChange={onChange} placeholder="Type a column, Enter" />;
  }
  const rest = columns.filter((c) => !chosen.includes(c));
  return (
    <div className="tw:flex tw:flex-col tw:gap-2">
      {chosen.length ? (
        <div className="tw:flex tw:flex-wrap tw:gap-1">
          {chosen.map((c) => (
            <span key={c} className="tw:inline-flex tw:items-center tw:gap-1 tw:rounded-md tw:bg-secondary tw:px-2 tw:py-0.5 tw:font-mono tw:text-xs">
              {c}
              <button type="button" aria-label={`Remove ${c}`} className="tw:cursor-pointer tw:text-muted-foreground tw:hover:text-foreground" onClick={() => onChange(chosen.filter((x) => x !== c))}>
                <X className="tw:size-3" />
              </button>
            </span>
          ))}
        </div>
      ) : null}
      <SimpleSelect
        id={id}
        size="sm"
        value={undefined}
        placeholder={rest.length ? 'Add a column' : 'Every column is chosen'}
        disabled={!rest.length}
        options={rest.map((c) => ({ value: c, label: c }))}
        onChange={(v) => v && onChange([...chosen, v])}
      />
    </div>
  );
}

// Matches shown at once: a database may have thousands of tables.
export const MAX_TABLES_SHOWN = 200;

/** The tables whose name holds every word of `q` (any case), best first. */
export function matchTables(tables: TableChoice[], q: string): TableChoice[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) {
    return tables;
  }
  const hits = tables.filter((t) => {
    const name = t.name.toLowerCase();
    return words.every((w) => name.includes(w));
  });
  // the table itself named first, then its schema
  const bare = (n: string) => n.slice(n.lastIndexOf('.') + 1).toLowerCase();
  const rank = (t: TableChoice) => (bare(t.name) === words.join(' ') ? 0 : bare(t.name).startsWith(words[0]) ? 1 : 2);
  return hits.sort((a, b) => rank(a) - rank(b) || a.name.localeCompare(b.name));
}

function TableInput({
  id, value, onChange, connection, allowNew, placeholder,
}: {
  id: string; value: string; onChange: (v: string) => void; connection: string; allowNew?: boolean; placeholder?: string;
}) {
  const sources = useContext(FormSourcesContext);
  const [open, setOpen] = useState(false);
  const [q, setQ] = useState('');
  const list = connection ? sources.tables?.[connection] : undefined;
  const all = list?.tables ?? [];
  const matches = useMemo(() => matchTables(all, q), [all, q]);
  const shown = matches.slice(0, MAX_TABLES_SHOWN);
  const typed = q.trim();
  // A name not in the list: a new table of a destination, or, when nothing
  // matches, a table the list leaves out (the server checks it on run).
  const offerTyped = !!typed && !all.some((t) => t.name.toLowerCase() === typed.toLowerCase());

  const openChange = (next: boolean) => {
    if (next && connection) {
      sources.loadTables?.(connection);
    }
    setOpen(next);
    if (!next) {
      setQ('');
    }
  };
  const choose = (name: string) => {
    onChange(name);
    openChange(false);
  };

  return (
    <Popover open={open} onOpenChange={openChange}>
      <PopoverTrigger asChild>
        <Button
          id={id}
          type="button"
          variant="outline"
          disabled={!connection}
          className="tw:w-full tw:justify-between tw:font-normal"
        >
          <span className={cn('tw:truncate tw:font-mono tw:text-xs', !value && 'tw:font-sans tw:text-sm tw:text-muted-foreground')}>
            {value || (connection ? (placeholder ?? 'Choose a table') : 'Choose a connection first')}
          </span>
          <ChevronsUpDown className="tw:size-4 tw:opacity-50" />
        </Button>
      </PopoverTrigger>
      <PopoverContent className="tw:w-(--radix-popover-trigger-width) tw:min-w-72 tw:p-0" align="start">
        <Command shouldFilter={false}>
          <CommandInput value={q} onValueChange={setQ} placeholder="Search tables…" aria-label="Search tables" />
          <div className="tw:flex tw:items-center tw:justify-between tw:border-b tw:px-3 tw:py-1.5 tw:text-xs tw:text-muted-foreground">
            <span>
              {list?.loading && !all.length ? 'Loading tables…'
                : `${matches.length.toLocaleString()} of ${all.length.toLocaleString()} tables${matches.length > shown.length ? ` · first ${shown.length} shown` : ''}`}
            </span>
            <button
              type="button"
              aria-label="Reload the tables"
              title="Reload the tables"
              className="tw:cursor-pointer tw:hover:text-foreground"
              onClick={() => sources.loadTables?.(connection, true)}
            >
              {list?.loading ? <Spinner className="tw:size-3" /> : <RefreshCw className="tw:size-3" />}
            </button>
          </div>
          <CommandList className="tw:max-h-72">
            {list?.error ? <p className="tw:px-3 tw:py-2 tw:text-xs tw:text-destructive">{list.error}</p> : null}
            {!list?.loading || all.length ? (
              <CommandEmpty>{all.length ? 'No table matches.' : 'No table you may read.'}</CommandEmpty>
            ) : null}
            {shown.length ? (
              <CommandGroup>
                {shown.map((t) => (
                  <CommandItem
                    key={t.name}
                    value={t.name}
                    disabled={!!t.unavailable}
                    title={t.unavailable}
                    onSelect={() => choose(t.name)}
                  >
                    <Table2 className="tw:size-4 tw:opacity-60" />
                    <span className="tw:min-w-0 tw:flex-1 tw:truncate tw:font-mono tw:text-xs">{t.name}</span>
                    {!t.modeled ? <span className="tw:text-[10px] tw:text-muted-foreground">not modeled</span> : null}
                    {t.columns ? <span className="tw:text-[10px] tw:text-muted-foreground">{t.columns} cols</span> : null}
                    <Check className={cn('tw:size-4', value === t.name ? 'tw:opacity-100' : 'tw:opacity-0')} />
                  </CommandItem>
                ))}
              </CommandGroup>
            ) : null}
            {offerTyped && (allowNew || (!list?.loading && !matches.length)) ? (
              <CommandGroup>
                <CommandItem value={`typed:${typed}`} onSelect={() => choose(typed)}>
                  <Plus className="tw:size-4" />
                  <span>Use <span className="tw:font-mono">{typed}</span>{allowNew ? ' (new table)' : ''}</span>
                </CommandItem>
              </CommandGroup>
            ) : null}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}

export function FieldControl({
  field, config, onChange, compact,
}: {
  field: FieldSpec;
  config: Record<string, any>;
  onChange: (config: Record<string, any>) => void;
  // Inside a list row: smaller labels.
  compact?: boolean;
}) {
  const id = useId();
  const sources = useContext(FormSourcesContext);
  if (field.show && !field.show(config)) {
    return null;
  }
  const value = getPath(config, field.key);
  const set = (v: any) => onChange(setPath(config, field.key, v));
  const label = (
    <Label htmlFor={id} className={cn(compact ? 'tw:text-xs tw:text-muted-foreground' : null)}>
      {field.label}
      {field.required ? <span className="tw:text-destructive">*</span> : null}
    </Label>
  );
  const help = field.help ? <p className="tw:text-xs tw:text-muted-foreground">{field.help}</p> : null;
  const wrap = (control: React.ReactNode) => (
    <div className="tw:flex tw:min-w-0 tw:flex-col tw:gap-1.5" data-field={field.key}>
      {label}
      {control}
      {help}
    </div>
  );

  switch (field.kind) {
    case 'text':
    case 'secret':
      return wrap(
        <Input
          id={id}
          type={field.kind === 'secret' ? 'password' : 'text'}
          value={value ?? ''}
          placeholder={field.placeholder}
          onChange={(e) => set(e.target.value)}
          autoComplete="off"
        />,
      );
    case 'textarea':
    case 'code':
      return wrap(
        <Textarea
          id={id}
          value={value ?? ''}
          placeholder={field.placeholder}
          spellCheck={false}
          className={cn('tw:min-h-20', field.kind === 'code' ? 'tw:font-mono tw:text-xs' : null)}
          onChange={(e) => set(e.target.value)}
        />,
      );
    case 'number':
      return wrap(
        <Input
          id={id}
          type="number"
          value={value ?? ''}
          min={field.min}
          max={field.max}
          step={field.step}
          placeholder={field.placeholder}
          onChange={(e) => set(e.target.value === '' ? null : Number(e.target.value))}
        />,
      );
    case 'boolean':
      return (
        <div className="tw:flex tw:items-center tw:gap-2 tw:py-1" data-field={field.key}>
          <Switch id={id} checked={!!value} onCheckedChange={(v) => set(v)} />
          <Label htmlFor={id} className={cn('tw:font-normal', compact ? 'tw:text-xs' : null)}>{field.label}</Label>
        </div>
      );
    case 'select':
      return wrap(
        <SimpleSelect id={id} value={value ?? undefined} options={field.options} onChange={(v) => set(v ?? '')} placeholder={field.placeholder ?? 'Choose'} />,
      );
    case 'column':
      return wrap(<ColumnInput id={id} value={value} onChange={set} port={field.port} placeholder={field.placeholder} />);
    case 'columns':
      return wrap(<ColumnsInput id={id} value={value} onChange={set} port={field.port} />);
    case 'strings':
      return wrap(<TagsInput id={id} value={value ?? []} onChange={set} placeholder="Type, then Enter" />);
    case 'connection':
      return wrap(
        <SimpleSelect
          id={id}
          value={value || undefined}
          placeholder={sources.connections.length ? 'Choose a connection' : 'No connection you may use'}
          options={sources.connections.map((c) => ({ value: c, label: c }))}
          onChange={(v) => set(v ?? '')}
        />,
      );
    case 'table':
      return wrap(
        <TableInput
          id={id}
          value={value ?? ''}
          onChange={set}
          connection={config.connection ?? ''}
          allowNew={field.allowNew}
          placeholder={field.placeholder}
        />,
      );
    case 'storageFile':
      return wrap(
        <>
          <Input
            id={id}
            list={`${id}-files`}
            value={value ?? ''}
            placeholder="public/folder/file.csv"
            onFocus={sources.loadFiles}
            onChange={(e) => set(e.target.value)}
            autoComplete="off"
          />
          <datalist id={`${id}-files`}>
            {sources.files.map((f) => <option key={f} value={f} />)}
          </datalist>
        </>,
      );
    case 'storageFolder':
      return wrap(
        <>
          <Input
            id={id}
            list={`${id}-folders`}
            value={value ?? ''}
            placeholder="public/folder"
            onChange={(e) => set(e.target.value)}
            autoComplete="off"
          />
          <datalist id={`${id}-folders`}>
            {sources.folders.map((f) => <option key={f} value={f} />)}
          </datalist>
        </>,
      );
    case 'list':
      return <ListField id={id} field={field} rows={Array.isArray(value) ? value : []} onChange={set} label={label} help={help} />;
    default:
      return null;
  }
}

function ListField({
  id, field, rows, onChange, label, help,
}: {
  id: string;
  field: Extract<FieldSpec, { kind: 'list' }>;
  rows: Record<string, any>[];
  onChange: (rows: Record<string, any>[]) => void;
  label: React.ReactNode;
  help: React.ReactNode;
}) {
  const blank = useMemo(() => blankItem(field.item), [field.item]);
  const [focus, setFocus] = useState<number | null>(null);
  return (
    <div className="tw:flex tw:flex-col tw:gap-2" data-field={field.key} id={id}>
      {label}
      {rows.map((row, i) => (
        // eslint-disable-next-line react/no-array-index-key
        <div
          key={i}
          className={cn('tw:relative tw:grid tw:grid-cols-2 tw:gap-2 tw:rounded-md tw:border tw:bg-muted/30 tw:p-2 tw:pr-8', focus === i ? 'tw:border-ring' : null)}
          onFocus={() => setFocus(i)}
          onBlur={() => setFocus(null)}
          data-list-row={i}
        >
          {field.item.map((f) => (
            <div key={f.key} className={cn(f.kind === 'code' || f.kind === 'list' ? 'tw:col-span-2' : null)}>
              <FieldControl field={f} config={row} compact onChange={(next) => onChange(rows.map((r, j) => (j === i ? next : r)))} />
            </div>
          ))}
          <Button
            type="button"
            size="icon-xs"
            variant="ghost"
            className="tw:absolute tw:top-1 tw:right-1"
            aria-label={`Remove ${field.addLabel.replace(/^Add /, '')} ${i + 1}`}
            onClick={() => onChange(rows.filter((_, j) => j !== i))}
          >
            <X />
          </Button>
        </div>
      ))}
      <Button type="button" size="sm" variant="outline" className="tw:self-start" onClick={() => onChange([...rows, { ...blank }])}>
        <Plus />
        {field.addLabel}
      </Button>
      {help}
    </div>
  );
}
