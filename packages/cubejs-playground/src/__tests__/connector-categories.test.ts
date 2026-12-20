import { describe, expect, it } from 'vitest';

import { byCategory, categoryOf, CONNECTOR_CATEGORIES } from '../shared/connector-categories';
import envVarsDbMap from '../shared/env-vars-db-map';

describe('connector categories', () => {
  it('puts every connector of the map in a category, each in one only', () => {
    const drivers: string[] = envVarsDbMap.flatMap((g: any) => g.databases.map((db: any) => db.driver));
    for (const driver of drivers) {
      expect(categoryOf(driver).key, driver).not.toBe('other');
    }
    const listed = CONNECTOR_CATEGORIES.flatMap((c) => c.drivers);
    expect(new Set(listed).size).toBe(listed.length);
  });

  it('PI is under Industrial & time series, with its own logo', () => {
    expect(categoryOf('piwebapi').title).toBe('Industrial & time series');
    const pi = envVarsDbMap.flatMap((g: any) => g.databases).find((db: any) => db.driver === 'piwebapi') as any;
    expect(pi.title).toContain('PI');
    const svg = pi.logo.startsWith('data:') ? atob(pi.logo.split(',')[1]) : pi.logo;
    expect(svg).toMatch(/aria-label="PI"|piwebapi/);
  });

  it('groups in the categories\' order, each in its own, unknown ones last under Other', () => {
    const groups = byCategory([
      { driver: 'ga4' }, { driver: 'mysql' }, { driver: 'mystery' }, { driver: 'postgres' }, { driver: 'piwebapi' },
    ]);
    expect(groups.map((g) => [g.category.key, g.items.map((i) => i.driver)])).toEqual([
      ['databases', ['postgres', 'mysql']],
      ['industrial', ['piwebapi']],
      ['marketing', ['ga4']],
      ['other', ['mystery']],
    ]);
  });
});
