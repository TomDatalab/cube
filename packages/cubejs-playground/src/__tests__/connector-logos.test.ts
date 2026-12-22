import { describe, expect, it } from 'vitest';

import { CONNECTOR_LOGOS } from '../shared/connector-logos';
import envVarsDbMap from '../shared/env-vars-db-map';
import { REST_CONNECTORS } from '../shared/rest-connectors';

// Every connector the server builds (cubedriver's IMPLEMENTED_DB_TYPES).
const CONNECTORS = [
  'postgres', 'mysql', 'clickhouse', 'bigquery', 'snowflake', 'mssql', 'redshift', 'druid', 'firebolt',
  'cubestore', 'crate', 'materialize', 'questdb', 'vertica', 'mongobi', 'prestodb', 'trino', 'pinot',
  'athena', 'mysqlauroraserverless', 'dremio', 'ksql', 'databricks-jdbc', 'hive', 'oracle', 'sqlite', 'duckdb',
  'minio', 'ga4', 'youtube', 'searchconsole', 'meta', 'metaads', 'googleads', 'linkedin', 'tiktok', 'gbp',
  'threads', 'whatsapp', 'pinterest', 'microsoftads', 'sofiadb', 's3', 'ozone', 'azurestorage', 'ceph', 'criteo',
  'excel', 'ftp', 'ftpfolders', 'sftp', 'sftpfolders', 'gdrive', 'gdrivefolders', 'gsheets', 'onedrive', 'onedrivefolders', 'sharepoint', 'sharepointfolders', 'kaggle', 'gem', 'huggingface', 'hana', 'sap_s4hana', 'sap_extractors', 'oracle_erp', 'netsuite', 'salesforce', 'sybase', 'sybaseiq', 'teradata', 'piwebapi', 'gcs',
  ...REST_CONNECTORS.map((c) => c.id),
];

describe('connector logos', () => {
  it('every connector has a logo', () => {
    const mapped = new Map<string, string | undefined>(
      envVarsDbMap.flatMap((g: any) => g.databases.map((db: any) => [db.driver, db.logo]))
    );
    for (const driver of CONNECTORS) {
      const logo = mapped.get(driver) ?? CONNECTOR_LOGOS[driver]?.logo;
      expect(logo, driver).toBeTruthy();
    }
  });

  it('Global Energy Monitor asks for what its download form asks', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'gem')) as any;
    expect(entry.settings.map((x: any) => x.env)).toEqual([
      'CUBEJS_DB_GEM_NAME', 'CUBEJS_DB_GEM_EMAIL', 'CUBEJS_DB_GEM_ORGANIZATION', 'CUBEJS_DB_GEM_SECTOR', 'CUBEJS_DB_GEM_COUNTRY',
      'CUBEJS_DB_GEM_USE_CASE', 'CUBEJS_DB_GEM_TRACKERS', 'CUBEJS_DB_GEM_EMAIL_UPDATES',
    ]);
    expect(entry.databases[0].instructions).toContain('CC BY 4.0');
  });

  it('SofiaDB has the owl, and the storage forms ask for what each needs', () => {
    const entry = (driver: string) => envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === driver)) as any;
    const db = (driver: string) => entry(driver).databases.find((d: any) => d.driver === driver);
    expect(db('sofiadb').logo).toContain('sofiadb');
    const envs = (driver: string) => entry(driver).settings.map((s: any) => s.env);
    expect(envs('s3')).toEqual(expect.arrayContaining(['CUBEJS_DB_MINIO_REGION', 'CUBEJS_DB_NAME', 'CUBEJS_DB_USER', 'CUBEJS_DB_PASS']));
    expect(envs('ozone')).toEqual(expect.arrayContaining(['CUBEJS_DB_HOST', 'CUBEJS_DB_PORT']));
    expect(envs('azurestorage')).toEqual([
      'CUBEJS_DB_USER', 'CUBEJS_DB_AZURE_AUTH', 'CUBEJS_DB_PASS', 'CUBEJS_DB_AZURE_SAS_TOKEN', 'CUBEJS_DB_NAME',
      'CUBEJS_DB_AZURE_QUERY_CONNECTION',
    ]);
    expect(db('azurestorage').instructions).toContain('h5_ls');
    expect(envs('ceph')).toEqual(expect.arrayContaining(['CUBEJS_DB_HOST', 'CUBEJS_DB_PORT', 'CUBEJS_DB_NAME']));
    expect(envs('sftpfolders')).toEqual(envs('sftp'));
    expect(db('ftpfolders').title).toBe('FTP — folders as tables');
    expect(envs('gsheets')).toContain('CUBEJS_DB_GSHEETS_SPREADSHEET_IDS');
    expect(envs('sharepoint')).toContain('CUBEJS_DB_SHAREPOINT_SITE_URL');
    expect(envs('hana')).toEqual(expect.arrayContaining(['CUBEJS_DB_HOST', 'CUBEJS_DB_HANA_SCHEMA', 'CUBEJS_DB_SSL']));
    expect(envs('netsuite')).toContain('CUBEJS_DB_NETSUITE_TOKEN_SECRET');
    expect(envs('salesforce')).toEqual(expect.arrayContaining(['CUBEJS_DB_SALESFORCE_URL', 'CUBEJS_DB_SALESFORCE_CLIENT_ID', 'CUBEJS_DB_SALESFORCE_CLIENT_SECRET', 'CUBEJS_DB_SALESFORCE_OBJECTS']));
    expect(db('salesforce').logo).toContain('salesforce');
    expect(envs('sap_extractors')).toContain('CUBEJS_DB_SAP_URL');
    expect(envs('sybaseiq')).toEqual(envs('sybase'));
    expect(envs('teradata')).toContain('CUBEJS_DB_TERADATA_SYSTEM');
    expect(envs('criteo')).toEqual(expect.arrayContaining(['CUBEJS_DB_CRITEO_CLIENT_ID', 'CUBEJS_DB_CRITEO_CLIENT_SECRET', 'CUBEJS_DB_CRITEO_ADVERTISER_IDS']));
  });

  it('the LinkedIn form offers the API version its error hint names', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'linkedin')) as any;
    const envs = entry.settings.map((s: any) => s.env);
    expect(envs).toContain('CUBEJS_DB_LINKEDIN_API_VERSION');
    const text = entry.databases[0].instructions;
    expect(text).toContain('30 days');
  });

  it('the TikTok form offers the ad and the business account settings', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'tiktok')) as any;
    const envs = entry.settings.map((s: any) => s.env);
    for (const env of [
      'CUBEJS_DB_TIKTOK_ACCESS_TOKEN', 'CUBEJS_DB_TIKTOK_ADVERTISER_IDS', 'CUBEJS_DB_TIKTOK_BUSINESS_ID',
      'CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN', 'CUBEJS_DB_TIKTOK_APP_ID', 'CUBEJS_DB_TIKTOK_APP_SECRET',
      'CUBEJS_DB_TIKTOK_REFRESH_TOKEN', 'CUBEJS_DB_TIKTOK_DAYS',
    ]) {
      expect(envs).toContain(env);
    }
    expect(entry.databases[0].instructions).toContain('28 days');
  });

  it('the Google Business Profile form offers its OAuth settings and filters', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'gbp')) as any;
    const envs = entry.settings.map((s: any) => s.env);
    for (const env of [
      'CUBEJS_DB_GBP_CLIENT_ID', 'CUBEJS_DB_GBP_CLIENT_SECRET', 'CUBEJS_DB_GBP_REFRESH_TOKEN',
      'CUBEJS_DB_GBP_ACCOUNT_IDS', 'CUBEJS_DB_GBP_LOCATION_IDS', 'CUBEJS_DB_GBP_DAYS',
    ]) {
      expect(envs).toContain(env);
    }
    const text = entry.databases[0].instructions;
    expect(text).toContain('business.manage');
    expect(text).toContain('approved');
  });

  it('the Threads form offers its token and explains the renewal', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'threads')) as any;
    const envs = entry.settings.map((s: any) => s.env);
    for (const env of ['CUBEJS_DB_THREADS_ACCESS_TOKEN', 'CUBEJS_DB_THREADS_USER_ID', 'CUBEJS_DB_THREADS_DAYS']) {
      expect(envs).toContain(env);
    }
    const text = entry.databases[0].instructions;
    expect(text).toContain('threads_manage_insights');
    expect(text).toContain('th_refresh_token');
  });

  it('the WhatsApp Business form offers its token and WABA ids and explains template analytics', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'whatsapp')) as any;
    const envs = entry.settings.map((s: any) => s.env);
    for (const env of ['CUBEJS_DB_WHATSAPP_ACCESS_TOKEN', 'CUBEJS_DB_WHATSAPP_WABA_IDS', 'CUBEJS_DB_WHATSAPP_DAYS']) {
      expect(envs).toContain(env);
    }
    const text = entry.databases[0].instructions;
    expect(text).toContain('whatsapp_business_management');
    expect(text).toContain('is_enabled_for_insights');
  });

  it('the Pinterest form offers the refresh grant, an access token alone and the ad accounts', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'pinterest')) as any;
    const envs = entry.settings.map((s: any) => s.env);
    for (const env of [
      'CUBEJS_DB_PINTEREST_CLIENT_ID',
      'CUBEJS_DB_PINTEREST_CLIENT_SECRET',
      'CUBEJS_DB_PINTEREST_REFRESH_TOKEN',
      'CUBEJS_DB_PINTEREST_ACCESS_TOKEN',
      'CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS',
      'CUBEJS_DB_PINTEREST_DAYS',
    ]) {
      expect(envs).toContain(env);
    }
    const text = entry.databases[0].instructions;
    expect(text).toContain('user_accounts:read');
    expect(text).toContain('ads:read');
  });

  it('the Microsoft Advertising form offers its credentials, accounts and report wait', () => {
    const entry = envVarsDbMap.find((g: any) => g.databases.some((db: any) => db.driver === 'microsoftads')) as any;
    expect(entry.databases[0].title).toBe('Microsoft Advertising');
    const envs = entry.settings.map((s: any) => s.env);
    for (const env of [
      'CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN',
      'CUBEJS_DB_MICROSOFTADS_CLIENT_ID',
      'CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET',
      'CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN',
      'CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID',
      'CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS',
      'CUBEJS_DB_MICROSOFTADS_DAYS',
      'CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS',
    ]) {
      expect(envs).toContain(env);
    }
    const text = entry.databases[0].instructions;
    expect(text).toContain('msads.manage');
    expect(text).toContain('offline_access');
  });
});
