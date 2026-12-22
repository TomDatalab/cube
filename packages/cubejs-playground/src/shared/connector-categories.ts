import { restDrivers } from './rest-connectors';

// The categories the connector pickers group connectors by, in the order
// they are shown; a connector of none of them is under "Other".
export type ConnectorCategory = { key: string; title: string; drivers: string[] };

export const CONNECTOR_CATEGORIES: ConnectorCategory[] = [
  {
    key: 'databases',
    title: 'Databases',
    drivers: [
      'postgres', 'mysql', 'mysqlauroraserverless', 'mssql', 'oracle', 'sqlite', 'mongobi', 'crate',
      'materialize', 'hana', 'sybase', 'sybaseiq', 'teradata',
    ],
  },
  {
    key: 'warehouses',
    title: 'Warehouses & query engines',
    drivers: [
      'snowflake', 'bigquery', 'redshift', 'databricks-jdbc', 'clickhouse', 'sofiadb', 'athena', 'firebolt',
      'prestodb', 'trino', 'hive', 'dremio', 'druid', 'pinot', 'duckdb', 'questdb', 'ksql', 'vertica', 'cubestore',
    ],
  },
  {
    key: 'industrial',
    title: 'Industrial & time series',
    drivers: ['piwebapi'],
  },
  {
    key: 'storage',
    title: 'Object storage & data lakes',
    drivers: ['minio', 's3', 'gcs', 'ozone', 'ceph', 'azurestorage'],
  },
  {
    key: 'files',
    title: 'Files & drives',
    drivers: [
      'excel', 'gsheets', 'gdrive', 'gdrivefolders', 'onedrive', 'onedrivefolders', 'sharepoint', 'sharepointfolders',
      'ftp', 'ftpfolders', 'sftp', 'sftpfolders', 'kaggle', 'gem', 'huggingface',
    ],
  },
  {
    key: 'business',
    title: 'ERP & CRM',
    drivers: ['sap_s4hana', 'sap_extractors', 'oracle_erp', 'netsuite', 'salesforce', ...restDrivers('business')],
  },
  {
    key: 'marketing',
    title: 'Marketing & social',
    drivers: [
      'ga4', 'searchconsole', 'googleads', 'gbp', 'youtube', 'meta', 'metaads', 'threads', 'whatsapp', 'linkedin',
      'tiktok', 'pinterest', 'microsoftads', 'criteo', ...restDrivers('marketing'),
    ],
  },
  { key: 'productivity', title: 'Work, collaboration & dev', drivers: restDrivers('productivity') },
  { key: 'security', title: 'Security & audit logs', drivers: restDrivers('security') },
  { key: 'streaming', title: 'Streaming & messaging', drivers: restDrivers('streaming') },
  { key: 'web3', title: 'Blockchain & Web3', drivers: restDrivers('web3') },
];

export const OTHER_CATEGORY: ConnectorCategory = { key: 'other', title: 'Other', drivers: [] };

export function categoryOf(driver: string): ConnectorCategory {
  return CONNECTOR_CATEGORIES.find((c) => c.drivers.includes(driver)) ?? OTHER_CATEGORY;
}

// `items` by category, in the categories' order and, within one, in the
// category's own order (an unlisted driver last, as it came); empty
// categories are left out.
export function byCategory<T extends { driver: string }>(items: T[]): { category: ConnectorCategory; items: T[] }[] {
  return [...CONNECTOR_CATEGORIES, OTHER_CATEGORY]
    .map((category) => {
      const rank = (d: string) => {
        const i = category.drivers.indexOf(d);
        return i < 0 ? Number.MAX_SAFE_INTEGER : i;
      };
      const mine = items
        .map((item, at) => ({ item, at }))
        .filter(({ item }) => categoryOf(item.driver).key === category.key)
        .sort((a, b) => rank(a.item.driver) - rank(b.item.driver) || a.at - b.at)
        .map(({ item }) => item);
      return { category, items: mine };
    })
    .filter((group) => group.items.length > 0);
}
