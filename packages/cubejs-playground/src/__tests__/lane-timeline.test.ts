import { describe, expect, it } from 'vitest';

import { newChart, toCubeQuery } from '../pages/Explorer/dashboards';
import {
  dayOfFilter, hourTicks, laneModel, laneQuery, statusKind, wallClock,
} from '../pages/Explorer/lanes';
import { VISUAL_BY_ID } from '../pages/Explorer/visuals';

const kind = (f: string) => (/inicio|fim/.test(f) ? 'time' : 'dimension') as any;
const chart = () => ({
  ...newChart('laneTimeline', {}, []),
  wells: {
    group: ['A.poco'], groupDetails: ['A.unidade', 'A.cabo'], lane: ['A.interrogador'], tags: ['A.tecnologia', 'A.estado'],
    start: ['A.inicio'], end: ['A.fim'], label: ['A.tecnologia'], status: ['A.status'],
  },
});
const row = (poco: string, int: string, tec: string, inicio: string, fim: string, status: string) => ({
  'A.poco': poco, 'A.unidade': 'P-74', 'A.cabo': `CB-${poco}`, 'A.interrogador': int, 'A.tecnologia': tec, 'A.estado': 'Operacional',
  'A.inicio': inicio, 'A.fim': fim, 'A.status': status,
});
const ROWS = [
  row('PO-7401', 'INT-7401-DAS', 'DAS', '2026-12-19T01:00:00.000', '2026-12-19T03:30:00.000', 'Concluída'),
  row('PO-7401', 'INT-7401-DAS', 'DAS', '2026-12-19T14:00:00.000', '2026-12-19T16:00:00.000', 'Agendada'),
  row('PO-7401', 'INT-7401-DTS', 'DTS', '2026-12-19T23:00:00.000', '2026-12-20T01:00:00.000', 'Em aquisição'),
  row('PO-7402', 'INT-7402-DAS', 'DAS', '2026-12-19T09:00:00.000', '2026-12-19T10:00:00.000', 'Concluída'),
  row('PO-7402', 'INT-7402-DAS', 'DAS', '2026-12-20T09:00:00.000', '2026-12-20T10:00:00.000', 'Agendada'),
];

describe('lane timeline', () => {
  it('has a group, its details, a lane, its tags, start, end, a bar label and a status', () => {
    expect(VISUAL_BY_ID.laneTimeline.wells.map((w) => [w.id, w.required ?? false])).toEqual([
      ['group', false], ['groupDetails', false], ['lane', true], ['tags', false],
      ['start', true], ['end', true], ['label', false], ['status', false],
    ]);
  });

  it('asks the start and end as they are (no granularity), in order of start', () => {
    const q = toCubeQuery(chart() as any, kind)!;
    expect(q.timeDimensions).toBeUndefined();
    expect(q.dimensions).toEqual(expect.arrayContaining(['A.poco', 'A.interrogador', 'A.inicio', 'A.fim', 'A.status']));
    expect(q.order).toEqual({ 'A.inicio': 'asc' });
  });

  it('reads wall-clock times without time zone shifts', () => {
    expect(wallClock('2026-12-19T14:30:00.000')).toEqual({ day: '2026-12-19', minutes: 870 });
    expect(wallClock('2026-12-19 08:05:00')).toEqual({ day: '2026-12-19', minutes: 485 });
    expect(wallClock('2026-12-19')).toEqual({ day: '2026-12-19', minutes: 0 });
    expect(wallClock('nope')).toBeNull();
    expect(wallClock(null)).toBeNull();
  });

  it('reads the status of a bar in Portuguese or English', () => {
    expect(statusKind('Concluída')).toBe('done');
    expect(statusKind('done')).toBe('done');
    expect(statusKind('Agendada')).toBe('scheduled');
    expect(statusKind('Scheduled')).toBe('scheduled');
    expect(statusKind('Em aquisição')).toBe('running');
    expect(statusKind('Running')).toBe('running');
    expect(statusKind('Cancelada')).toBe('other');
  });

  it('groups lanes under their group, bars of one day, clipped to it', () => {
    const m = laneModel(ROWS as any, chart() as any, (_f, v) => String(v), '2026-12-19');
    expect(m.day).toBe('2026-12-19');
    expect(m.groups.map((g) => [g.name, g.details, g.lanes.map((l) => l.name)])).toEqual([
      ['PO-7401', 'P-74 · CB-PO-7401', ['INT-7401-DAS', 'INT-7401-DTS']],
      ['PO-7402', 'P-74 · CB-PO-7402', ['INT-7402-DAS']],
    ]);
    const das = m.groups[0].lanes[0];
    expect(das.tags).toEqual(['DAS', 'Operacional']);
    expect(das.bars.map((b) => [b.from, b.to, b.label, b.kind])).toEqual([[60, 210, 'DAS', 'done'], [840, 960, 'DAS', 'scheduled']]);
    // Across midnight: up to the end of the day.
    expect(m.groups[0].lanes[1].bars.map((b) => [b.from, b.to, b.kind])).toEqual([[1380, 1440, 'running']]);
    // The next day's bar is left out.
    expect(m.groups[1].lanes[0].bars).toHaveLength(1);
    expect(m.statuses).toEqual([
      { name: 'Concluída', kind: 'done' }, { name: 'Agendada', kind: 'scheduled' }, { name: 'Em aquisição', kind: 'running' },
    ]);
  });

  it('shows the day asked, else today when it has bars, else the first day', () => {
    expect(laneModel(ROWS as any, chart() as any, (_f, v) => String(v), null, '2026-12-20').day).toBe('2026-12-20');
    expect(laneModel(ROWS as any, chart() as any, (_f, v) => String(v), null, '2027-01-01').day).toBe('2026-12-19');
  });

  it('puts the lanes with no group under one unnamed group', () => {
    const c = { ...chart(), wells: { ...chart().wells, group: [] } };
    const m = laneModel(ROWS as any, c as any, (_f, v) => String(v), '2026-12-19');
    expect(m.groups).toHaveLength(1);
    expect(m.groups[0].name).toBe('');
  });

  it('takes the day of a date filter on the start field', () => {
    const active = [
      { id: 'x', cube: 'A', member: 'A.tecnologia', filters: [{ member: 'A.tecnologia', operator: 'equals', values: ['DAS'] }] },
      { id: 'd', cube: 'A', member: 'A.inicio', filters: [{ member: 'A.inicio', operator: 'inDateRange', values: ['2026-12-20', '2026-12-20'] }] },
    ];
    expect(dayOfFilter(active as any, 'A.inicio')).toBe('2026-12-20');
    expect(dayOfFilter(active as any, 'A.fim')).toBeNull();
  });

  it('marks the hours along the day, closer as it zooms', () => {
    expect(hourTicks(1)).toEqual([0, 3, 6, 9, 12, 15, 18, 21, 24]);
    expect(hourTicks(2)).toHaveLength(13);
    expect(hourTicks(4)).toHaveLength(25);
  });

  it('asks the day of the date filter, else today, and every bar of it', () => {
    const q = toCubeQuery(chart() as any, kind)!;
    const today = laneQuery(q, chart() as any, '2026-12-22');
    expect(today.filters).toEqual([{ member: 'A.inicio', operator: 'inDateRange', values: ['2026-12-22', '2026-12-22'] }]);
    expect(today.limit).toBeGreaterThanOrEqual(20000);
    // A date filter of the dashboard already brings its day: nothing added.
    const day = { member: 'A.inicio', operator: 'inDateRange', values: ['2026-12-20', '2026-12-20'] };
    expect(laneQuery({ ...q, filters: [day] }, chart() as any, '2026-12-22').filters).toEqual([day]);
    // Another visual is left as it is.
    const bar = { ...q, limit: 1000 };
    expect(laneQuery(bar, { ...chart(), visual: 'bar' } as any, '2026-12-22')).toBe(bar);
  });
});
