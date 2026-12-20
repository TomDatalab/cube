import { readdirSync, readFileSync } from 'fs';
import { resolve } from 'path';
import { describe, expect, it } from 'vitest';

import { categoryOf } from '../shared/connector-categories';
import envVarsDbMap from '../shared/env-vars-db-map';
import { monogramLogo, readableOn, REST_CONNECTORS, restEnvVar } from '../shared/rest-connectors';
import { isSecretSetting } from '../shared/secret-setting';

const entry = (driver: string) => envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === driver)) as any;

describe('REST connectors', () => {
  it('the copy is the catalog the server reads', () => {
    const server = readFileSync(resolve(__dirname, '../../../../rust/cube/cubedriver/src/files/rest/connectors.json'), 'utf8');
    expect(REST_CONNECTORS).toEqual(JSON.parse(server));
    expect(REST_CONNECTORS.length).toBeGreaterThanOrEqual(75);
  });

  it('every connector has a form with its logo, settings and the common limits', () => {
    for (const c of REST_CONNECTORS) {
      const group = entry(c.id);
      expect(group, c.id).toBeTruthy();
      const db = group.databases.find((d: any) => d.driver === c.id);
      expect(db.logo, c.id).toMatch(/^(data:image\/svg\+xml|\/.*\.svg$)/);
      expect(db.instructions, c.id).toContain('Read-only');
      const envs = group.settings.map((s: any) => s.env);
      expect(envs, c.id).toEqual([
        ...c.settings.map((s) => restEnvVar(c.id, s.key)),
        restEnvVar(c.id, 'max_rows'),
        restEnvVar(c.id, 'refresh_minutes'),
        restEnvVar(c.id, 'days'),
      ]);
    }
  });

  it('a secret setting is masked in the form and kept out of the edit form by the server', () => {
    for (const c of REST_CONNECTORS) {
      for (const s of c.settings.filter((x) => x.secret)) {
        expect(isSecretSetting(restEnvVar(c.id, s.key)), `${c.id}.${s.key}`).toBe(true);
      }
    }
  });

  it('each one is in its category, not under Other', () => {
    for (const c of REST_CONNECTORS) {
      expect(categoryOf(c.id).key, c.id).toBe(c.category);
    }
    expect(categoryOf('gcs').key).toBe('storage');
    expect(categoryOf('kafka').title).toBe('Streaming & messaging');
    expect(categoryOf('okta').title).toBe('Security & audit logs');
    expect(categoryOf('binance_web3').title).toBe('Blockchain & Web3');
  });

  it('a connector with a brand logo shows it, the others a monogram', () => {
    const logos = readdirSync(resolve(__dirname, '../img/db/rest')).map((f) => f.replace(/\.svg$/, ''));
    expect(logos.length).toBeGreaterThanOrEqual(60);
    for (const c of REST_CONNECTORS) {
      const db = entry(c.id).databases.find((d: any) => d.driver === c.id);
      if (logos.includes(c.id)) {
        expect(db.logo, c.id).not.toMatch(/^data:image\/svg\+xml;utf8/);
      } else {
        expect(db.logo, c.id).toMatch(/^data:image\/svg\+xml;utf8/);
      }
    }
    expect(entry('gcs').databases[0].logo).not.toMatch(/^data:image\/svg\+xml;utf8/);
  });

  it('the names of the variables are the server’s', () => {
    expect(restEnvVar('m365_audit', 'tenant_id')).toBe('CUBEJS_DB_M365_AUDIT_TENANT_ID');
  });

  it('a monogram is legible on its colour', () => {
    expect(readableOn('#FFFFFF')).toBe('#111111');
    expect(readableOn('#000000')).toBe('#FFFFFF');
    expect(decodeURIComponent(monogramLogo('#FF7A59', 'HS'))).toContain('>HS</text>');
  });

  it('Google Cloud Storage asks for an HMAC key and a bucket', () => {
    const envs = entry('gcs').settings.map((s: any) => s.env);
    expect(envs).toEqual(['CUBEJS_DB_NAME', 'CUBEJS_DB_USER', 'CUBEJS_DB_PASS', 'CUBEJS_DB_HOST']);
  });
});
