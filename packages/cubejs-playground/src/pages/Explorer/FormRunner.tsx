// A form as people fill it: its items on the grid, the values they type, and what its tables,
// searches, options and buttons run on the server (`runForm`, from the saved form).

import {
  CSSProperties, ReactNode, useCallback, useEffect, useMemo, useRef, useState,
} from 'react';
import { RefreshCw, Search, Star, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { RadioGroup, RadioGroupItem } from '@/components/ui/radio-group';
import { Switch } from '@/components/ui/switch';
import { Textarea } from '@/components/ui/textarea';
import { Confirm, notify, SimpleSelect, Spinner } from '@/components/kit';
import { cn } from '@/lib/utils';

import {
  actionValues, Choice, FORM_COLUMNS, FormContent, FormItem, initialValues, isInput, runForm, RunResult, validate, Values, valuesFromRow,
} from './forms';

export const FORM_ROW_HEIGHT = 32;
export const FORM_MARGIN = 12;

type TableState = { status: 'idle' | 'loading' | 'ready' | 'error'; columns: string[]; rows: unknown[][]; truncated?: boolean; error?: string; page: number };

const cellText = (v: unknown) => {
  if (v === null || v === undefined) return '';
  if (typeof v === 'object') return JSON.stringify(v);
  return String(v);
};

// ---- One item ----

function ChoiceList({
  item, value, onChange, disabled, options,
}: { item: FormItem; value: unknown; onChange: (v: unknown) => void; disabled?: boolean; options: Choice[] }) {
  if (item.kind === 'radio') {
    return (
      <RadioGroup value={typeof value === 'string' ? value : ''} onValueChange={onChange} disabled={disabled} className="tw:flex tw:flex-wrap tw:gap-x-4 tw:gap-y-1">
        {options.map((o) => (
          <label key={o.value} className="tw:flex tw:items-center tw:gap-1.5 tw:text-sm">
            <RadioGroupItem value={o.value} aria-label={o.label} />
            {o.label}
          </label>
        ))}
      </RadioGroup>
    );
  }
  const picked = Array.isArray(value) ? value.map(String) : [];
  return (
    <div className="tw:flex tw:flex-wrap tw:gap-x-4 tw:gap-y-1">
      {options.map((o) => (
        <label key={o.value} className="tw:flex tw:items-center tw:gap-1.5 tw:text-sm">
          <Checkbox
            checked={picked.includes(o.value)}
            disabled={disabled}
            aria-label={o.label}
            onCheckedChange={(on) => onChange(on ? [...picked, o.value] : picked.filter((p) => p !== o.value))}
          />
          {o.label}
        </label>
      ))}
    </div>
  );
}

const INPUT_TYPES: Partial<Record<FormItem['kind'], string>> = {
  text: 'text', email: 'email', phone: 'tel', url: 'url', password: 'password', date: 'date', datetime: 'datetime-local', time: 'time', color: 'color',
};

/** An input's control: what the value looks like and how it changes. */
export function InputControl({
  item, value, onChange, disabled, options, invalid,
}: {
  item: FormItem; value: unknown; onChange: (v: unknown) => void; disabled?: boolean; options: Choice[]; invalid?: boolean;
}) {
  const id = `form-input-${item.id}`;
  const common = {
    id, disabled: disabled || item.readOnly, 'aria-invalid': invalid || undefined, 'data-testid': `form-input-${item.id}`,
  };
  switch (item.kind) {
    case 'textarea':
      return <Textarea {...common} className="tw:h-full tw:min-h-0 tw:resize-none" placeholder={item.placeholder} maxLength={item.maxLength} value={String(value ?? '')} onChange={(e) => onChange(e.target.value)} />;
    case 'number':
      return (
        <Input
          {...common}
          type="number"
          placeholder={item.placeholder}
          min={item.min}
          max={item.max}
          step={item.step ?? 'any'}
          value={value === null || value === undefined ? '' : String(value)}
          onChange={(e) => onChange(e.target.value === '' ? null : Number(e.target.value))}
        />
      );
    case 'checkbox':
      return (
        <label className="tw:flex tw:items-center tw:gap-2 tw:text-sm">
          <Checkbox {...common} checked={value === true} onCheckedChange={(on) => onChange(on === true)} />
          {item.label}
          {item.required ? <span className="tw:text-destructive">*</span> : null}
        </label>
      );
    case 'toggle':
      return (
        <label className="tw:flex tw:items-center tw:gap-2 tw:text-sm">
          <Switch {...common} checked={value === true} onCheckedChange={(on) => onChange(on)} />
          {item.label}
          {item.required ? <span className="tw:text-destructive">*</span> : null}
        </label>
      );
    case 'select':
      return (
        <SimpleSelect
          id={id}
          value={typeof value === 'string' && value ? value : undefined}
          onChange={(v) => onChange(v ?? '')}
          options={options.map((o) => ({ value: o.value, label: o.label }))}
          placeholder={item.placeholder || 'Choose…'}
          disabled={disabled || item.readOnly}
          allowClear={!item.required}
        />
      );
    case 'multiselect':
    case 'radio':
      return <ChoiceList item={item} value={value} onChange={onChange} disabled={disabled || item.readOnly} options={options} />;
    case 'rating': {
      const max = Math.min(10, Math.max(1, item.max ?? 5));
      const n = typeof value === 'number' ? value : 0;
      return (
        <div className="tw:flex tw:gap-0.5" role="radiogroup" aria-label={item.label} data-testid={`form-input-${item.id}`}>
          {Array.from({ length: max }, (_, i) => i + 1).map((s) => (
            <button
              key={s}
              type="button"
              role="radio"
              aria-checked={n === s}
              aria-label={`${s}`}
              disabled={disabled || item.readOnly}
              onClick={() => onChange(n === s ? null : s)}
              className="tw:cursor-pointer tw:border-0 tw:bg-transparent tw:p-0.5 tw:disabled:cursor-default"
            >
              <Star className={cn('tw:size-5', s <= n ? 'tw:fill-amber-400 tw:text-amber-400' : 'tw:text-muted-foreground')} />
            </button>
          ))}
        </div>
      );
    }
    case 'slider': {
      const v = typeof value === 'number' ? value : (item.min ?? 0);
      return (
        <div className="tw:flex tw:items-center tw:gap-3">
          <input
            {...common}
            type="range"
            min={item.min ?? 0}
            max={item.max ?? 100}
            step={item.step ?? 1}
            value={v}
            onChange={(e) => onChange(Number(e.target.value))}
            className="tw:flex-1 tw:accent-[var(--primary)]"
          />
          <span className="tw:w-12 tw:text-right tw:text-sm tw:tabular-nums">{value === null || value === undefined ? '—' : v}</span>
        </div>
      );
    }
    case 'hidden':
      return null;
    default:
      return (
        <Input
          {...common}
          type={INPUT_TYPES[item.kind] ?? 'text'}
          placeholder={item.placeholder}
          maxLength={item.maxLength}
          value={String(value ?? '')}
          onChange={(e) => onChange(e.target.value)}
          className={item.kind === 'color' ? 'tw:h-9 tw:w-20 tw:p-1' : undefined}
        />
      );
  }
}

/** A display item: heading, text, image, divider, spacer. */
export function DisplayItem({ item }: { item: FormItem }) {
  const align = { textAlign: item.align ?? 'left' } as CSSProperties;
  switch (item.kind) {
    case 'heading': {
      const size = item.level === 3 ? 'tw:text-base' : item.level === 2 ? 'tw:text-xl' : 'tw:text-2xl';
      return <div role="heading" aria-level={item.level ?? 1} style={align} className={cn('tw:font-semibold tw:leading-tight', size)}>{item.text}</div>;
    }
    case 'paragraph':
      return <p style={align} className="tw:m-0 tw:whitespace-pre-wrap tw:text-sm tw:text-muted-foreground">{item.text}</p>;
    case 'image':
      return item.src
        ? <img src={item.src} alt={item.alt ?? ''} className="tw:size-full" style={{ objectFit: item.fit ?? 'contain' }} />
        : <div className="tw:flex tw:size-full tw:items-center tw:justify-center tw:rounded tw:border tw:border-dashed tw:border-border tw:text-xs tw:text-muted-foreground">Image: choose a file in its properties</div>;
    case 'divider':
      return <hr className="tw:my-auto tw:w-full tw:border-border" />;
    default:
      return null;
  }
}

/** An item's frame: its label, help and error around the control. */
export function Labeled({
  item, error, children,
}: { item: FormItem; error?: string; children: ReactNode }) {
  const own = item.kind === 'checkbox' || item.kind === 'toggle';
  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-1">
      {!own && item.label ? (
        <Label htmlFor={`form-input-${item.id}`} className="tw:text-sm">
          {item.label}
          {item.required ? <span className="tw:text-destructive">*</span> : null}
        </Label>
      ) : null}
      <div className={cn('tw:min-h-0', item.kind === 'textarea' ? 'tw:flex-1' : '')}>{children}</div>
      {error ? <p className="tw:m-0 tw:text-xs tw:text-destructive" role="alert">{error}</p> : null}
      {!error && item.help ? <p className="tw:m-0 tw:text-xs tw:text-muted-foreground">{item.help}</p> : null}
    </div>
  );
}

// ---- The data table ----

function DataTableItem({
  item, state, onReload, onPick, onDelete, onPage, live,
}: {
  item: FormItem;
  state: TableState | undefined;
  onReload: () => void;
  onPick: (row: unknown[], columns: string[]) => void;
  onDelete: (row: unknown[], columns: string[]) => Promise<void>;
  onPage: (page: number) => void;
  live: boolean;
}) {
  const size = Math.max(1, item.pageSize ?? 10);
  const columns = state?.columns.length ? state.columns : item.columns ?? [];
  const rows = state?.rows ?? [];
  const pages = Math.max(1, Math.ceil(rows.length / size));
  const page = Math.min(state?.page ?? 0, pages - 1);
  const shown = rows.slice(page * size, page * size + size);
  return (
    <div className="tw:flex tw:h-full tw:min-h-0 tw:flex-col tw:gap-1" data-testid={`form-table-${item.id}`}>
      <div className="tw:flex tw:items-center tw:gap-2">
        {item.label ? <span className="tw:text-sm tw:font-medium">{item.label}</span> : null}
        {state?.status === 'loading' ? <Spinner /> : null}
        <span className="tw:ml-auto tw:text-xs tw:text-muted-foreground">
          {state?.status === 'ready' ? `${rows.length}${state.truncated ? '+' : ''} row(s)` : ''}
        </span>
        <Button variant="ghost" size="icon-xs" aria-label="Reload" title="Reload" onClick={onReload} disabled={!live}>
          <RefreshCw />
        </Button>
      </div>
      <div className="tw:min-h-0 tw:flex-1 tw:overflow-auto tw:rounded-md tw:border tw:border-border">
        <table className="tw:w-full tw:border-collapse tw:text-sm">
          <thead className="tw:sticky tw:top-0 tw:bg-muted">
            <tr>
              {columns.map((c) => <th key={c} className="tw:px-2 tw:py-1 tw:text-left tw:font-medium">{c}</th>)}
              {item.allowDelete ? <th className="tw:w-8" aria-label="Actions" /> : null}
            </tr>
          </thead>
          <tbody>
            {state?.status === 'error' ? (
              <tr><td colSpan={columns.length + 1} className="tw:px-2 tw:py-3 tw:text-destructive">{state.error}</td></tr>
            ) : null}
            {state?.status === 'ready' && !rows.length ? (
              <tr><td colSpan={columns.length + 1} className="tw:px-2 tw:py-3 tw:text-muted-foreground">No rows</td></tr>
            ) : null}
            {!live ? (
              <tr><td colSpan={columns.length + 1} className="tw:px-2 tw:py-3 tw:text-muted-foreground">The rows show when the form is filled (Preview, once saved).</td></tr>
            ) : null}
            {shown.map((row, i) => (
              <tr
                key={`${page}-${i}`}
                className={cn('tw:border-t tw:border-border', item.pickRow ? 'tw:cursor-pointer tw:hover:bg-accent' : '')}
                onClick={() => item.pickRow && onPick(row, columns)}
                data-testid="form-table-row"
              >
                {row.map((v, j) => <td key={j} className="tw:max-w-64 tw:truncate tw:px-2 tw:py-1">{cellText(v)}</td>)}
                {item.allowDelete ? (
                  <td className="tw:px-1" onClick={(e) => e.stopPropagation()}>
                    <Confirm title="Delete this row from the database?" okText="Delete" onConfirm={() => onDelete(row, columns)}>
                      <Button variant="ghost" size="icon-xs" aria-label="Delete row" title="Delete row" data-testid="form-row-delete">
                        <Trash2 className="tw:text-destructive" />
                      </Button>
                    </Confirm>
                  </td>
                ) : null}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {pages > 1 ? (
        <div className="tw:flex tw:items-center tw:justify-end tw:gap-2 tw:text-xs">
          <Button variant="outline" size="xs" disabled={page === 0} onClick={() => onPage(page - 1)}>Previous</Button>
          <span>{`${page + 1} / ${pages}`}</span>
          <Button variant="outline" size="xs" disabled={page >= pages - 1} onClick={() => onPage(page + 1)}>Next</Button>
        </div>
      ) : null}
    </div>
  );
}

// ---- The form ----

/** Where an item sits on the 12 columns, as CSS grid placement. */
export const gridPlace = (item: FormItem): CSSProperties => ({
  gridColumn: `${item.layout.x + 1} / span ${item.layout.w}`,
  gridRow: `${item.layout.y + 1} / span ${item.layout.h}`,
});

/**
 * The form filled in. `formId` is the saved form the server runs (`live`): without it, or with
 * unsaved changes (`stale`), the buttons and tables say so instead of running.
 */
export function FormRunner({
  basePath, formId, content, stale,
}: { basePath: string; formId: string; content: FormContent; stale?: boolean }) {
  const { items } = content;
  const [values, setValues] = useState<Values>(() => initialValues(items));
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [tables, setTables] = useState<Record<string, TableState>>({});
  const [searches, setSearches] = useState<Record<string, string>>({});
  const [options, setOptions] = useState<Record<string, Choice[]>>({});
  const live = !stale;
  const searchFor = useRef<Record<string, string>>({});

  // New items (while designing) start with their initial value.
  useEffect(() => {
    setValues((v) => ({ ...initialValues(items), ...v }));
  }, [items]);

  const loadTable = useCallback(async (item: FormItem) => {
    if (!live || !item.table || !item.columns?.length) return;
    setTables((t) => ({ ...t, [item.id]: { ...(t[item.id] ?? { columns: [], rows: [], page: 0 }), status: 'loading' } }));
    try {
      const r = await runForm(basePath, formId, { element: item.id, operation: 'select', search: searchFor.current[item.id] || undefined });
      setTables((t) => ({
        ...t, [item.id]: { status: 'ready', columns: r.columns ?? [], rows: r.rows ?? [], truncated: r.truncated, page: 0 },
      }));
    } catch (e: any) {
      setTables((t) => ({ ...t, [item.id]: { status: 'error', columns: [], rows: [], error: e?.message || 'Could not read the rows', page: 0 } }));
    }
  }, [basePath, formId, live]);

  const tableItems = useMemo(() => items.filter((i) => i.kind === 'table'), [items]);
  const tableKey = tableItems.map((t) => `${t.id}:${t.table}:${(t.columns ?? []).join(',')}`).join('|');
  useEffect(() => {
    tableItems.forEach((t) => { loadTable(t); });
  }, [tableKey, loadTable]);

  const optionKey = items.filter((i) => i.optionsFrom).map((i) => `${i.id}:${JSON.stringify(i.optionsFrom)}`).join('|');
  useEffect(() => {
    if (!live) return;
    items.filter((i) => i.optionsFrom?.table && i.optionsFrom?.column).forEach(async (i) => {
      try {
        const r: RunResult = await runForm(basePath, formId, { element: i.id, operation: 'options' });
        setOptions((o) => ({ ...o, [i.id]: (r.options ?? []).map((x) => ({ value: cellText(x.value), label: cellText(x.label) })) }));
      } catch (e: any) {
        notify.error(`${i.label || i.id}: ${e?.message || 'could not read the options'}`);
      }
    });
  }, [optionKey, live, basePath, formId]);

  const reload = (targets?: string[]) => tableItems
    .filter((t) => !targets?.length || targets.includes(t.id))
    .forEach((t) => { loadTable(t); });

  const clear = () => {
    setValues(initialValues(items));
    setErrors({});
  };

  async function press(button: FormItem) {
    const action = button.action;
    if (!action) return;
    switch (action.kind) {
      case 'clear':
        clear();
        return;
      case 'refresh':
        reload(action.targets);
        return;
      case 'url':
        if (action.url && /^https?:\/\//i.test(action.url)) window.open(action.url, '_blank', 'noopener,noreferrer');
        else notify.error('The button\'s URL must start with http:// or https://');
        return;
      default:
        break;
    }
    if (!live) {
      notify.info('Save the form first: the server runs the form as saved.');
      return;
    }
    const table = action.table ?? '';
    const fields = items.filter((i) => isInput(i.kind) && i.column && (!i.table || i.table === table));
    const found = validate(action.kind === 'delete' ? [] : fields, values);
    setErrors(found);
    if (Object.keys(found).length) {
      notify.error('Check the highlighted fields');
      return;
    }
    const sent = actionValues(items, values, table);
    setBusy(button.id);
    try {
      await runForm(basePath, formId, { element: button.id, values: sent });
      notify.success(action.successMessage || content.settings.successMessage || 'Saved');
      const then = action.then ?? 'none';
      if (then === 'clear' || then === 'clearAndRefresh') clear();
      if (then === 'refresh' || then === 'clearAndRefresh') reload(action.targets);
    } catch (e: any) {
      notify.error(e?.message || 'The action failed');
    } finally {
      setBusy(null);
    }
  }

  async function deleteRow(item: FormItem, row: unknown[], columns: string[]) {
    const key: Record<string, unknown> = {};
    (item.key ?? []).forEach((k) => {
      const at = columns.indexOf(k);
      if (at >= 0) key[k] = row[at];
    });
    try {
      await runForm(basePath, formId, { element: item.id, operation: 'delete', key });
      notify.success('Row deleted');
      loadTable(item);
    } catch (e: any) {
      notify.error(e?.message || 'Could not delete the row');
    }
  }

  const render = (item: FormItem) => {
    if (isInput(item.kind)) {
      if (item.kind === 'hidden') return null;
      const own = item.optionsFrom ? options[item.id] ?? [] : item.options ?? [];
      return (
        <Labeled item={item} error={errors[item.id]}>
          <InputControl
            item={item}
            value={values[item.id]}
            options={own}
            invalid={Boolean(errors[item.id])}
            onChange={(v) => {
              setValues((s) => ({ ...s, [item.id]: v }));
              if (errors[item.id]) setErrors(({ [item.id]: _, ...rest }) => rest);
            }}
          />
        </Labeled>
      );
    }
    if (item.kind === 'table') {
      return (
        <DataTableItem
          item={item}
          state={tables[item.id]}
          live={live}
          onReload={() => loadTable(item)}
          onPage={(page) => setTables((t) => ({ ...t, [item.id]: { ...t[item.id], page } }))}
          onPick={(row, columns) => setValues((v) => valuesFromRow(items, columns, row, v))}
          onDelete={(row, columns) => deleteRow(item, row, columns)}
        />
      );
    }
    if (item.kind === 'search') {
      const target = tableItems.find((t) => t.id === item.target);
      const go = () => {
        if (!target) return;
        searchFor.current[target.id] = searches[item.id] ?? '';
        loadTable(target);
      };
      return (
        <Labeled item={item}>
          <form
            className="tw:flex tw:gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              go();
            }}
          >
            <Input
              aria-label={item.label || 'Search'}
              data-testid={`form-search-${item.id}`}
              placeholder={item.placeholder}
              value={searches[item.id] ?? ''}
              onChange={(e) => setSearches((s) => ({ ...s, [item.id]: e.target.value }))}
            />
            <Button type="submit" variant="secondary" disabled={!target || !live}>
              <Search />
              {item.buttonLabel || 'Search'}
            </Button>
          </form>
        </Labeled>
      );
    }
    if (item.kind === 'button') {
      const run = () => press(item);
      const button = (
        <Button
          variant={item.variant ?? 'default'}
          className="tw:w-full"
          disabled={busy !== null}
          data-testid={`form-button-${item.id}`}
          onClick={item.action?.confirm ? undefined : run}
        >
          {busy === item.id ? <Spinner className="tw:text-current" /> : null}
          {item.label || 'Button'}
        </Button>
      );
      return (
        <div className="tw:flex tw:h-full tw:items-end">
          {item.action?.confirm ? <Confirm title={item.action.confirm} okText="Continue" onConfirm={run}>{button}</Confirm> : button}
        </div>
      );
    }
    return <DisplayItem item={item} />;
  };

  const rows = items.reduce((n, i) => Math.max(n, i.layout.y + i.layout.h), 0);
  return (
    <div
      data-testid="form-runner"
      className="tw:mx-auto tw:grid tw:w-full"
      style={{
        maxWidth: content.settings.maxWidth ?? undefined,
        gridTemplateColumns: `repeat(${FORM_COLUMNS}, minmax(0, 1fr))`,
        gridTemplateRows: `repeat(${Math.max(rows, 1)}, minmax(${FORM_ROW_HEIGHT}px, auto))`,
        gap: FORM_MARGIN,
      }}
    >
      {items.map((item) => (
        <div key={item.id} style={gridPlace(item)} className="tw:min-w-0" data-form-item={item.id}>
          {render(item)}
        </div>
      ))}
    </div>
  );
}
