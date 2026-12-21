// @vitest-environment jsdom
import { act, createElement, useState } from 'react';
import { createRoot } from 'react-dom/client';
import {
  afterEach, beforeEach, describe, expect, it, vi,
} from 'vitest';

import { SqlEditor } from '../pages/Explorer/SqlEditor';
import type { SqlTable } from '../pages/Explorer/sqlRunner';

(globalThis as any).IS_REACT_ACT_ENVIRONMENT = true;

const TABLES: SqlTable[] = [
  { table: 'public.orders', cubes: ['orders'], columns: ['id', 'region'] },
  { table: 'public.users', cubes: ['users'], columns: ['id', 'name'] },
];

describe('SqlEditor', () => {
  let host: HTMLElement;
  let root: ReturnType<typeof createRoot>;
  let sql = '';
  const run = vi.fn();

  function Harness() {
    const [value, setValue] = useState('');
    sql = value;
    return createElement(SqlEditor, {
      value, onChange: setValue, onRun: run, tables: TABLES, dialect: 'postgres',
    });
  }

  const area = () => host.querySelector('textarea') as HTMLTextAreaElement;
  const options = () => [...host.querySelectorAll('[role="option"]')].map((o) => o.textContent);
  const selected = () => host.querySelector('[aria-selected="true"]')?.textContent;

  function type(text: string) {
    const el = area();
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value')!.set!;
    act(() => {
      setter.call(el, text);
      el.setSelectionRange(text.length, text.length);
      el.dispatchEvent(new Event('input', { bubbles: true }));
    });
  }
  function key(name: string, init: KeyboardEventInit = {}) {
    act(() => {
      area().dispatchEvent(new KeyboardEvent('keydown', { key: name, bubbles: true, cancelable: true, ...init }));
    });
  }

  beforeEach(() => {
    run.mockClear();
    host = document.createElement('div');
    document.body.appendChild(host);
    root = createRoot(host);
    act(() => root.render(createElement(Harness)));
  });

  afterEach(() => {
    act(() => root.unmount());
    document.body.innerHTML = '';
  });

  it('suggests the tables after FROM and takes the chosen one with Enter', () => {
    type('SELECT * FROM pub');
    expect(options()).toEqual(['Tpublic.ordersorders', 'Tpublic.usersusers']);
    key('ArrowDown');
    expect(selected()).toBe('Tpublic.usersusers');
    key('Enter');
    expect(sql).toBe('SELECT * FROM public.users');
    expect(host.querySelector('[role="listbox"]')).toBeNull();
    expect(run).not.toHaveBeenCalled();
  });

  it('suggests the columns of the alias after its dot', () => {
    type('SELECT * FROM public.orders o WHERE o.');
    expect(options()).toEqual(['Cidpublic.orders', 'Cregionpublic.orders']);
    key('Escape');
    expect(host.querySelector('[role="listbox"]')).toBeNull();
  });

  it('opens on Ctrl+Space and runs on Ctrl+Enter', () => {
    type('SELECT ');
    expect(host.querySelector('[role="listbox"]')).toBeNull();
    key(' ', { ctrlKey: true });
    expect(options().length).toBeGreaterThan(0);
    key('Enter', { ctrlKey: true });
    expect(run).toHaveBeenCalledTimes(1);
    expect(host.querySelector('[role="listbox"]')).toBeNull();
  });

  it('numbers the lines beside the text, keeping up with it as it scrolls', () => {
    const numbers = () => [...host.querySelectorAll('[data-testid="sql-line-numbers"] > *')].map((n) => n.textContent);
    expect(numbers()).toEqual(['1']);
    type('SELECT *\nFROM orders\nWHERE id = 1');
    expect(numbers()).toEqual(['1', '2', '3']);
    // Lines do not wrap, so each number stays beside its line.
    expect(area().getAttribute('wrap')).toBe('off');
    const gutter = host.querySelector('[data-testid="sql-line-numbers"]') as HTMLElement;
    expect(gutter.getAttribute('aria-hidden')).toBe('true');
    act(() => {
      area().scrollTop = 40;
      area().dispatchEvent(new Event('scroll'));
    });
    expect(gutter.scrollTop).toBe(40);
    type('SELECT 1');
    expect(numbers()).toEqual(['1']);
  });
});
