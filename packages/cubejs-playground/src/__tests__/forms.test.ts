import { describe, expect, it } from 'vitest';

import {
  actionValues, emptyForm, FormItem, formProblems, formXml, initialValues, newItem, parseFormContent, parseFormXml, serializeForm,
  validate, valuesFromRow,
} from '../pages/Explorer/forms';
import { itemForColumn } from '../pages/Explorer/FormEditor';
import { kindForColumn } from '../pages/Explorer/FormPanes';

const field = (over: Partial<FormItem>): FormItem => ({
  id: over.id ?? 'f', kind: 'text', layout: { x: 0, y: 0, w: 6, h: 2 }, ...over,
});

describe('forms', () => {
  it('places new items below the others with ids of their kind', () => {
    const a = newItem('text', {}, []);
    const b = newItem('text', {}, [a]);
    expect([a.id, b.id]).toEqual(['text1', 'text2']);
    expect(b.layout.y).toBe(a.layout.h);
    expect(newItem('button', {}, []).action).toEqual({ kind: 'insert', then: 'clearAndRefresh' });
  });

  it('reads back what it saved, leaving out unknown kinds and duplicate ids', () => {
    const content = { ...emptyForm(), connection: 'db', items: [field({ id: 'name', column: 'name', required: true })] };
    const back = parseFormContent(serializeForm(content));
    expect(back.content).toEqual(content);
    expect(back.warning).toBeUndefined();
    const odd = parseFormContent(JSON.stringify({ items: [field({ id: 'a' }), field({ id: 'a' }), { id: 'x', kind: 'video' }] }));
    expect(odd.content.items.map((i) => i.id)).toEqual(['a']);
    expect(odd.warning).toMatch(/2 item/);
    expect(parseFormContent('{not json').warning).toMatch(/could not be read/);
  });

  it('keeps layouts on the 12 columns', () => {
    const { content } = parseFormContent(JSON.stringify({ items: [{ id: 'w', kind: 'text', layout: { x: 11, y: -3, w: 40, h: 0 } }] }));
    expect(content.items[0].layout).toEqual({ x: 0, y: 0, w: 12, h: 1 });
  });

  it('validates required fields, e-mails, patterns and limits', () => {
    const items = [
      field({ id: 'n', label: 'Name', required: true }),
      field({ id: 'e', kind: 'email', label: 'Mail' }),
      field({ id: 'c', label: 'CEP', pattern: '[0-9]{5}-[0-9]{3}' }),
      field({ id: 'a', kind: 'number', label: 'Age', min: 0, max: 120 }),
      field({ id: 'ok', kind: 'checkbox', label: 'Terms', required: true }),
    ];
    const errors = validate(items, {
      n: ' ', e: 'nope', c: '12345678', a: 130, ok: false,
    });
    expect(Object.keys(errors).sort()).toEqual(['a', 'c', 'e', 'n', 'ok']);
    expect(validate(items, {
      n: 'Ana', e: 'a@b.co', c: '12345-678', a: 30, ok: true,
    })).toEqual({});
  });

  it('sends the fields of the action\'s table by column', () => {
    const items = [
      field({ id: 'n', column: 'name' }),
      field({ id: 'a', kind: 'number', column: 'age', table: 'people' }),
      field({ id: 'o', column: 'other', table: 'orders' }),
      field({ id: 'free' }),
      field({ id: 'd', kind: 'date', column: 'born' }),
    ];
    expect(actionValues(items, {
      n: 'Ana', a: 3, o: 'x', free: 'y', d: '',
    }, 'people')).toEqual({ name: 'Ana', age: 3, born: null });
  });

  it('fills the fields from a picked row', () => {
    const items = [
      field({ id: 'id', kind: 'hidden', column: 'id' }),
      field({ id: 'n', column: 'name' }),
      field({ id: 'v', kind: 'checkbox', column: 'vip' }),
      field({ id: 't', kind: 'multiselect', column: 'tags' }),
    ];
    const values = valuesFromRow(items, ['id', 'name', 'vip', 'tags'], [7, 'Ana', 1, 'a,b'], initialValues(items));
    expect(values).toEqual({
      id: '7', n: 'Ana', v: true, t: ['a', 'b'],
    });
  });

  it('lists what the setup lacks', () => {
    const content = {
      ...emptyForm(),
      items: [
        { ...newItem('button', {}, []), id: 'b' },
        { ...newItem('table', {}, []), id: 't', allowDelete: true },
        { ...newItem('search', {}, []), id: 's' },
      ],
    };
    const messages = formProblems(content).map((p) => p.message);
    expect(messages[0]).toMatch(/connection/);
    expect(messages.join('\n')).toMatch(/inserts into/);
    expect(messages.join('\n')).toMatch(/table it shows/);
    expect(messages.join('\n')).toMatch(/needs the key/);
    expect(messages.join('\n')).toMatch(/searches/);
  });

  it('exports and imports XML, images and quotes included', () => {
    const content = {
      ...emptyForm(),
      connection: 'a "db" & co',
      items: [
        field({ id: 'h', kind: 'heading', text: '<Cadastro> & "mais"' }),
        field({ id: 'img', kind: 'image', src: 'data:image/png;base64,iVBORw0KGgo=' }),
      ],
    };
    const back = parseFormXml(formXml({ name: 'Cadastro & co', content }));
    expect(back.name).toBe('Cadastro & co');
    expect(back.content).toEqual(content);
    expect(back.warnings).toEqual([]);
    expect(() => parseFormXml('<dashboard/>')).toThrow(/not a form/);
    expect(() => parseFormXml('<form')).toThrow(/not valid XML/);
  });

  it('suggests an input for a column by its type', () => {
    expect(kindForColumn({ name: 'age', type: 'integer', primaryKey: false })).toBe('number');
    expect(kindForColumn({ name: 'born', type: 'date', primaryKey: false })).toBe('date');
    expect(kindForColumn({ name: 'at', type: 'timestamp with time zone', primaryKey: false })).toBe('datetime');
    expect(kindForColumn({ name: 'ok', type: 'boolean', primaryKey: false })).toBe('checkbox');
    expect(kindForColumn({ name: 'email', type: 'varchar', primaryKey: false })).toBe('email');
    const item = itemForColumn('people', { name: 'first_name', type: 'text', primaryKey: false }, {}, []);
    expect(item).toMatchObject({ kind: 'text', column: 'first_name', table: 'people', label: 'First name' });
    expect(kindForColumn({ name: 'notes', type: 'longtext', primaryKey: false })).toBe('textarea');
  });
});
