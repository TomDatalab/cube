// @vitest-environment jsdom
import { act, createElement } from 'react';
import { createRoot, Root } from 'react-dom/client';
import {
  afterEach, beforeEach, describe, expect, it, vi,
} from 'vitest';

import {
  FieldControl, FormSourcesContext, matchTables, type FormSources, type TableChoice,
} from '../pages/Pipelines/editor/FieldControl';
import { componentOf as componentSpec } from '../pages/Pipelines/catalog';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const t = (name: string, extra: Partial<TableChoice> = {}): TableChoice => ({
  name, columns: 3, modeled: true, ...extra,
});
const TABLES = [t('main.cidades'), t('public.orders'), t('public.order_items'), t('sales.customers', { modeled: false }), t('hr.salaries', { unavailable: 'No access' })];

describe('matchTables', () => {
  it('keeps every table for an empty search', () => {
    expect(matchTables(TABLES, '  ')).toHaveLength(TABLES.length);
  });

  it('matches every word in any case, the table named itself first', () => {
    expect(matchTables(TABLES, 'ORDER').map((x) => x.name)).toEqual(['public.order_items', 'public.orders']);
    expect(matchTables(TABLES, 'orders').map((x) => x.name)).toEqual(['public.orders']);
    expect(matchTables(TABLES, 'public items').map((x) => x.name)).toEqual(['public.order_items']);
    expect(matchTables(TABLES, 'nothing')).toEqual([]);
  });
});

describe('the table field of a database component', () => {
  let host: HTMLDivElement;
  let root: Root;
  beforeEach(() => {
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    // Radix measures the trigger
    (globalThis as any).ResizeObserver ??= class { observe() {} unobserve() {} disconnect() {} };
    Element.prototype.scrollIntoView ??= () => undefined;
  });
  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    document.body.innerHTML = '';
  });

  const tableField = (type: string) => componentSpec(type)!.fields.find((f) => f.key === 'table')!;

  function render(type: string, config: Record<string, any>, sources: Partial<FormSources>, onChange = vi.fn()) {
    const value: FormSources = {
      columns: () => null, connections: ['forms_demo'], folders: [], files: [], loadFiles: () => undefined, ...sources,
    };
    act(() => root.render(createElement(FormSourcesContext.Provider, { value }, createElement(FieldControl, { field: tableField(type), config, onChange }))));
    return onChange;
  }
  const trigger = () => host.querySelector('[data-field="table"] button') as HTMLButtonElement;
  const open = () => act(() => {
    trigger().click();
  });
  const items = () => [...document.querySelectorAll('[cmdk-item]')].map((e) => e.textContent ?? '');
  const search = (q: string) => act(() => {
    const input = document.querySelector('input[aria-label="Search tables"]') as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
    setter.call(input, q);
    input.dispatchEvent(new Event('input', { bubbles: true }));
  });

  it('asks for the tables of the chosen connection and lists them with a search', () => {
    const loadTables = vi.fn();
    const onChange = render('source.connection', { connection: 'forms_demo', mode: 'table', table: '' }, {
      tables: { forms_demo: { loading: false, tables: TABLES } }, loadTables,
    });
    expect(trigger().textContent).toContain('Choose a table');
    open();
    expect(loadTables).toHaveBeenCalledWith('forms_demo');
    expect(document.body.textContent).toContain('5 of 5 tables');
    expect(items().some((i) => i.includes('sales.customers') && i.includes('not modeled'))).toBe(true);

    search('order');
    expect(document.body.textContent).toContain('2 of 5 tables');
    // a source offers a typed name only when nothing matches
    expect(items().some((i) => i.startsWith('Use'))).toBe(false);
    expect(items().filter((i) => i.includes('public.'))).toHaveLength(2);

    const orders = [...document.querySelectorAll('[cmdk-item]')].find((e) => e.textContent?.includes('public.orders'))!;
    act(() => (orders as HTMLElement).click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ table: 'public.orders' }));
  });

  it('lets a source use a table the list leaves out when nothing matches', () => {
    const onChange = render('source.connection', { connection: 'forms_demo', mode: 'table', table: '' }, {
      tables: { forms_demo: { loading: false, tables: TABLES } }, loadTables: vi.fn(),
    });
    open();
    search('audit.events');
    const offer = [...document.querySelectorAll('[cmdk-item]')].find((e) => e.textContent?.startsWith('Use'))!;
    expect(offer.textContent).not.toContain('(new table)');
    act(() => (offer as HTMLElement).click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ table: 'audit.events' }));
  });

  it('is disabled until a connection is chosen', () => {
    render('source.connection', { connection: '', mode: 'table', table: '' }, {});
    expect(trigger().disabled).toBe(true);
    expect(trigger().textContent).toContain('Choose a connection first');
  });

  it('offers a new table name in a destination', () => {
    const onChange = render('sink.connection', { connection: 'forms_demo', table: '' }, {
      tables: { forms_demo: { loading: false, tables: TABLES } }, loadTables: vi.fn(),
    });
    open();
    search('staging.new_rows');
    const offer = [...document.querySelectorAll('[cmdk-item]')].find((e) => e.textContent?.includes('(new table)'))!;
    expect(offer.textContent).toContain('staging.new_rows');
    act(() => (offer as HTMLElement).click());
    expect(onChange).toHaveBeenLastCalledWith(expect.objectContaining({ table: 'staging.new_rows' }));
  });

  it('shows why the tables could not be listed', () => {
    render('source.connection', { connection: 'forms_demo', mode: 'table', table: 'main.cidades' }, {
      tables: { forms_demo: { loading: false, tables: [], error: 'HTTP 403' } }, loadTables: vi.fn(),
    });
    expect(trigger().textContent).toContain('main.cidades');
    open();
    expect(document.body.textContent).toContain('HTTP 403');
  });
});
