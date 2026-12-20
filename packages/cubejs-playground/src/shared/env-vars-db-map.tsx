import logoPostgres from '../img/db/postgres.svg';
import logoMysql from '../img/db/mysql.svg';
import logoAthena from '../img/db/athena.svg';
import logoClickhouse from '../img/db/clickhouse.svg';
import logoCrate from '../img/db/crate.svg';
import logoFirebolt from '../img/db/firebolt.svg';
import logoHive from '../img/db/hive.svg';
import logoRedshift from '../img/db/redshift.svg';
import logoPresto from '../img/db/presto.svg';
import logoSnowflake from '../img/db/snowflake.svg';
import logoOracle from '../img/db/oracle.svg';
import logoMssql from '../img/db/mssql.svg';
import logoBigquery from '../img/db/bigquery.svg';
import logoMongodb from '../img/db/mongodb.svg';
import logoDruid from '../img/db/druid.svg';
import logoQuestdb from '../img/db/questdb.svg';
import logoMaterialize from '../img/db/materialize.svg';
import logoMinio from '../img/db/minio.svg';
import logoSofiadb from '../img/db/sofiadb.svg';
import logoS3 from '../img/db/s3.svg';
import logoOzone from '../img/db/ozone.svg';
import logoAzureStorage from '../img/db/azurestorage.svg';
import logoCeph from '../img/db/ceph.svg';
import logoCriteo from '../img/db/criteo.svg';
import logoExcel from '../img/db/excel.svg';
import logoFtp from '../img/db/ftp.svg';
import logoSftp from '../img/db/sftp.svg';
import logoGdrive from '../img/db/gdrive.svg';
import logoGsheets from '../img/db/gsheets.svg';
import logoOnedrive from '../img/db/onedrive.svg';
import logoSharepoint from '../img/db/sharepoint.svg';
import logoKaggle from '../img/db/kaggle.svg';
import logoGem from '../img/db/gem.svg';
import logoHuggingface from '../img/db/huggingface.svg';
import logoTeradata from '../img/db/teradata.svg';
import logoSap from '../img/db/sap.svg';
import logoSalesforce from '../img/db/salesforce.svg';
import logoGa4 from '../img/db/ga4.svg';
import logoYoutube from '../img/db/youtube.svg';
import logoPiwebapi from '../img/db/piwebapi.svg';
import logoSearchconsole from '../img/db/searchconsole.svg';
import logoMeta from '../img/db/meta.svg';
import logoMetaads from '../img/db/metaads.svg';
import logoGoogleads from '../img/db/googleads.svg';
import logoGbp from '../img/db/gbp.svg';
import logoLinkedin from '../img/db/linkedin.svg';
import logoTiktok from '../img/db/tiktok.svg';
import logoThreads from '../img/db/threads.svg';
import logoWhatsapp from '../img/db/whatsapp.svg';
import logoPinterest from '../img/db/pinterest.svg';
import logoMicrosoftads from '../img/db/microsoftads.svg';
import { connectorLogo, restConnectorGroups } from './rest-connectors';

const BASE_SERVER = [
  { env: 'CUBEJS_DB_HOST', title: 'Hostname' },
  { env: 'CUBEJS_DB_PORT', title: 'Port' },
];

const BASE_CRED = [
  { env: 'CUBEJS_DB_USER', title: 'Username' },
  { env: 'CUBEJS_DB_PASS', title: 'Password' },
];

const DB_NAME = { env: 'CUBEJS_DB_NAME', title: 'Database' };

const envVarsDbMap = [
  {
    databases: [
      { title: 'PostgreSQL', driver: 'postgres', logo: logoPostgres },
      { title: 'MySQL', driver: 'mysql', logo: logoMysql },
      { title: 'AWS Redshift', driver: 'redshift', logo: logoRedshift },
      { title: 'ClickHouse', driver: 'clickhouse', logo: logoClickhouse },
      {
        title: 'SofiaDB',
        driver: 'sofiadb',
        logo: logoSofiadb,
        instructions: 'SofiaDB over its HTTP port (<code>8201</code> on a local cluster), as ClickHouse is reached.',
      },
      { title: 'Hive/SparkSQL', driver: 'hive', logo: logoHive },
      { title: 'Oracle', driver: 'oracle', logo: logoOracle },
      { title: 'QuestDB', driver: 'questdb', logo: logoQuestdb },
      { title: 'Crate', driver: 'crate', logo: logoCrate },
    ],
    settings: [...BASE_SERVER, DB_NAME, ...BASE_CRED],
  },
  {
    databases: [{ title: 'MS SQL', driver: 'mssql', logo: logoMssql }],
    settings: [
      ...BASE_SERVER,
      ...BASE_CRED,
      DB_NAME,
      { env: 'CUBEJS_DB_DOMAIN', title: 'Domain Name' },
    ],
  },
  {
    databases: [
      {
        title: 'AWS Athena',
        driver: 'athena',
        logo: logoAthena,
        instructions: `
Specify the AWS access and secret keys with the <a href="https://docs.aws.amazon.com/athena/latest/ug/security-iam-athena.html" target="_blank">access necessary to run Athena queries</a>,
and the target AWS region and <a href="https://docs.aws.amazon.com/athena/latest/ug/querying.html" target="_blank">S3 output location</a> where query results are stored.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_AWS_KEY', title: 'AWS Access Key ID' },
      { env: 'CUBEJS_AWS_SECRET', title: 'AWS Secret Access Key' },
      { env: 'CUBEJS_AWS_REGION', title: 'AWS Region' },
      { env: 'CUBEJS_AWS_S3_OUTPUT_LOCATION', title: 'S3 Output Location' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Bigquery',
        driver: 'bigquery',
        logo: logoBigquery,
        instructions: `
Upload a service account JSON keyfile to connect to BigQuery.<br/>Alternatively, you can encode the key file with base64 and specify it manually.
    `,
      },
    ],
    settings: [
      {
        env: 'CUBEJS_DB_BQ_KEY_FILE',
        title: 'Upload a Service Account JSON file',
        type: 'base64upload',
        uploadTarget: 'CUBEJS_DB_BQ_CREDENTIALS',
        extractField: {
          jsonField: 'project_id',
          formField: 'CUBEJS_DB_BQ_PROJECT_ID',
        },
      },
      { env: 'CUBEJS_DB_BQ_PROJECT_ID', title: 'Project ID' },
      { env: 'CUBEJS_DB_BQ_CREDENTIALS', title: 'Encoded Key File' },
    ],
  },
  {
    databases: [
      {
        title: 'Firebolt',
        driver: 'firebolt',
        logo: logoFirebolt,
        instructions: `
Specify the Firebolt Service Account <a href="https://docs.firebolt.io/godocs/Guides/managing-your-organization/service-accounts.html" target="_blank">client ID and secret.</a>
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_USER', title: 'Client ID' },
      { env: 'CUBEJS_DB_PASS', title: 'Client Secret' },
      DB_NAME,
      { env: 'CUBEJS_FIREBOLT_ACCOUNT', title: 'Account' },
      { env: 'CUBEJS_FIREBOLT_ENGINE_NAME', title: 'Engine name' },
    ]
  },
  {
    databases: [{ title: 'MongoDB', driver: 'mongobi', logo: logoMongodb }],
    settings: [
      ...BASE_SERVER,
      ...BASE_CRED,
      DB_NAME,
      // { env: 'CUBEJS_DB_SSL', title: '' },
      // { env: 'CUBEJS_DB_SSL_CA', title: '' },
      // { env: 'CUBEJS_DB_SSL_CERT', title: '' },
      // { env: 'CUBEJS_DB_SSL_CIPHERS' },
      // { env: 'CUBEJS_DB_SSL_PASSPHRASE' }
    ],
  },
  {
    databases: [{ title: 'Materialize', driver: 'materialize', logo: logoMaterialize },],
    settings: [
      ...BASE_SERVER,
      ...BASE_CRED,
      DB_NAME,
      { env: 'CUBEJS_DB_MATERIALIZE_CLUSTER', title: 'Cluster' },
    ],
  },
  {
    databases: [
      { title: 'Snowflake', driver: 'snowflake', logo: logoSnowflake },
    ],
    settings: [
      ...BASE_CRED,
      DB_NAME,
      { env: 'CUBEJS_DB_SNOWFLAKE_ACCOUNT', title: 'Account' },
      { env: 'CUBEJS_DB_SNOWFLAKE_REGION', title: 'Region' },
      { env: 'CUBEJS_DB_SNOWFLAKE_WAREHOUSE', title: 'Warehouse' },
      { env: 'CUBEJS_DB_SNOWFLAKE_ROLE', title: 'Role' },
    ],
  },
  {
    databases: [{ title: 'Presto', driver: 'prestodb', logo: logoPresto }],
    settings: [
      ...BASE_SERVER,
      ...BASE_CRED,
      { env: 'CUBEJS_DB_CATALOG', title: 'Catalog' },
      { env: 'CUBEJS_DB_SCHEMA', title: 'Schema' },
    ],
  },
  {
    databases: [
      {
        title: 'MinIO',
        driver: 'minio',
        logo: logoMinio,
        instructions: `
Each folder of the bucket is a table: its Parquet, CSV, JSON, Delta Lake or Iceberg files, Hive-style
partition folders (<code>ano=2026/</code>) included. Leave the bucket empty to list every bucket.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Endpoint (host or http://host:9000)' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (9000)' },
      { env: 'CUBEJS_DB_NAME', title: 'Bucket' },
      { env: 'CUBEJS_DB_USER', title: 'Access Key' },
      { env: 'CUBEJS_DB_PASS', title: 'Secret Key' },
      { env: 'CUBEJS_DB_SSL', title: 'Use SSL (true/false)' },
      { env: 'CUBEJS_DB_MINIO_REGION', title: 'Region (us-east-1)' },
    ],
  },
  {
    databases: [
      {
        title: 'Amazon S3',
        driver: 's3',
        logo: logoS3,
        instructions: `
Each folder of the bucket is a table, as with MinIO. Leave the endpoint empty for Amazon S3 in the region;
fill it in for another S3-compatible service. Leave the bucket empty to list every bucket.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_MINIO_REGION', title: 'Region (us-east-1)' },
      { env: 'CUBEJS_DB_NAME', title: 'Bucket' },
      { env: 'CUBEJS_DB_USER', title: 'Access Key ID' },
      { env: 'CUBEJS_DB_PASS', title: 'Secret Access Key' },
      { env: 'CUBEJS_DB_HOST', title: 'Endpoint (empty for Amazon S3)' },
    ],
  },
  {
    databases: [
      {
        title: 'Apache Ozone',
        driver: 'ozone',
        logo: logoOzone,
        instructions: `
Ozone through its S3 gateway (<code>s3g</code>, port <code>9878</code>): each bucket of the
<code>s3v</code> volume, or one linked to it, is listed as with MinIO.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'S3 gateway (host or http://host:9878)' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (9878)' },
      { env: 'CUBEJS_DB_NAME', title: 'Bucket' },
      { env: 'CUBEJS_DB_USER', title: 'Access Key' },
      { env: 'CUBEJS_DB_PASS', title: 'Secret Key' },
      { env: 'CUBEJS_DB_SSL', title: 'Use SSL (true/false)' },
    ],
  },
  {
    databases: [
      {
        title: 'Ceph',
        driver: 'ceph',
        logo: logoCeph,
        instructions: `
Ceph through its RADOS Gateway's S3 API (port <code>7480</code> by default): each folder of a bucket is a table, as with
MinIO. Use the access and secret keys of a gateway user (<code>radosgw-admin user create</code>). Leave the bucket empty to list every bucket.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'RADOS Gateway (host or http://host:7480)' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (7480)' },
      { env: 'CUBEJS_DB_NAME', title: 'Bucket' },
      { env: 'CUBEJS_DB_USER', title: 'Access Key' },
      { env: 'CUBEJS_DB_PASS', title: 'Secret Key' },
      { env: 'CUBEJS_DB_SSL', title: 'Use SSL (true/false)' },
    ],
  },
  {
    databases: [
      {
        title: 'Excel',
        driver: 'excel',
        logo: logoExcel,
        instructions: `
Workbooks, CSV, Parquet and JSON files in the server's files folder (<code>CUBEJS_FILES_LOCAL_ROOT</code>) or at http(s) URLs.
Each sheet of a workbook is a table. Paths outside the files folder and URLs to the server's own network are refused.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_EXCEL_PATH', title: 'Files, folders or URLs (comma-separated)' },
    ],
  },
  {
    databases: [
      {
        title: 'FTP — files as tables',
        driver: 'ftp',
        logo: logoFtp,
        instructions: `
An FTP server's files under a folder (and its subfolders). Use SSL for explicit FTPS.
Each file is a table. Reads CSV, TSV, Parquet, JSON and Excel files (each sheet of a workbook is a table).
    `,
      },
      {
        title: 'FTP — folders as tables',
        driver: 'ftpfolders',
        logo: logoFtp,
        instructions: `
An FTP server's files under a folder (and its subfolders). Use SSL for explicit FTPS.
Each folder is a table: the rows of every file of its most common format in it, together by column name.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Host' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (21)' },
      { env: 'CUBEJS_DB_USER', title: 'User (anonymous)' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_FTP_PATH', title: 'Folder (the login folder by default)' },
      { env: 'CUBEJS_DB_SSL', title: 'Use FTPS (true/false)' },
    ],
  },
  {
    databases: [
      {
        title: 'SFTP — files as tables',
        driver: 'sftp',
        logo: logoSftp,
        instructions: `
An SSH server's files under a folder (and its subfolders), with a password or a private key. Pin the server's key with its SHA-256 fingerprint.
Each file is a table. Reads CSV, TSV, Parquet, JSON and Excel files (each sheet of a workbook is a table).
    `,
      },
      {
        title: 'SFTP — folders as tables',
        driver: 'sftpfolders',
        logo: logoSftp,
        instructions: `
An SSH server's files under a folder (and its subfolders), with a password or a private key. Pin the server's key with its SHA-256 fingerprint.
Each folder is a table: the rows of every file of its most common format in it, together by column name.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Host' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (22)' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_SFTP_PRIVATE_KEY', title: 'Private key (instead of the password)' },
      { env: 'CUBEJS_DB_SFTP_PASSPHRASE', title: 'Private key passphrase' },
      { env: 'CUBEJS_DB_SFTP_PATH', title: 'Folder (the login folder by default)' },
      { env: 'CUBEJS_DB_SFTP_HOST_KEY', title: 'Server key fingerprint (SHA256:…)' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Drive — files as tables',
        driver: 'gdrive',
        logo: logoGdrive,
        instructions: `
A Google Drive folder (and its subfolders), read with a service account: share the folder with its e-mail. Google Sheets spreadsheets in it are read as workbooks.
Each file is a table. Reads CSV, TSV, Parquet, JSON and Excel files (each sheet of a workbook is a table).
    `,
      },
      {
        title: 'Google Drive — folders as tables',
        driver: 'gdrivefolders',
        logo: logoGdrive,
        instructions: `
A Google Drive folder (and its subfolders), read with a service account: share the folder with its e-mail. Google Sheets spreadsheets in it are read as workbooks.
Each folder is a table: the rows of every file of its most common format in it, together by column name.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_GDRIVE_CREDENTIALS', title: 'Service account JSON key' },
      { env: 'CUBEJS_DB_GDRIVE_FOLDER_ID', title: 'Folder ID or URL' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Sheets',
        driver: 'gsheets',
        logo: logoGsheets,
        instructions: `
Google Sheets spreadsheets, each sheet a table, read with a service account: share each spreadsheet with its e-mail.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_GSHEETS_CREDENTIALS', title: 'Service account JSON key' },
      { env: 'CUBEJS_DB_GSHEETS_SPREADSHEET_IDS', title: 'Spreadsheet IDs or URLs (comma-separated)' },
    ],
  },
  {
    databases: [
      {
        title: 'OneDrive — files as tables',
        driver: 'onedrive',
        logo: logoOnedrive,
        instructions: `
A user's OneDrive folder, through Microsoft Graph with an app registration that has the Files.Read.All application permission (admin consent).
Each file is a table. Reads CSV, TSV, Parquet, JSON and Excel files (each sheet of a workbook is a table).
    `,
      },
      {
        title: 'OneDrive — folders as tables',
        driver: 'onedrivefolders',
        logo: logoOnedrive,
        instructions: `
A user's OneDrive folder, through Microsoft Graph with an app registration that has the Files.Read.All application permission (admin consent).
Each folder is a table: the rows of every file of its most common format in it, together by column name.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_MS_TENANT_ID', title: 'Tenant ID' },
      { env: 'CUBEJS_DB_MS_CLIENT_ID', title: 'Client ID' },
      { env: 'CUBEJS_DB_MS_CLIENT_SECRET', title: 'Client secret' },
      { env: 'CUBEJS_DB_ONEDRIVE_USER', title: 'User (e-mail or ID)' },
      { env: 'CUBEJS_DB_MS_PATH', title: 'Folder (the top by default)' },
    ],
  },
  {
    databases: [
      {
        title: 'SharePoint — files as tables',
        driver: 'sharepoint',
        logo: logoSharepoint,
        instructions: `
A SharePoint document library's folder, through Microsoft Graph with an app registration that has the Sites.Read.All application permission (admin consent).
Each file is a table. Reads CSV, TSV, Parquet, JSON and Excel files (each sheet of a workbook is a table).
    `,
      },
      {
        title: 'SharePoint — folders as tables',
        driver: 'sharepointfolders',
        logo: logoSharepoint,
        instructions: `
A SharePoint document library's folder, through Microsoft Graph with an app registration that has the Sites.Read.All application permission (admin consent).
Each folder is a table: the rows of every file of its most common format in it, together by column name.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_MS_TENANT_ID', title: 'Tenant ID' },
      { env: 'CUBEJS_DB_MS_CLIENT_ID', title: 'Client ID' },
      { env: 'CUBEJS_DB_MS_CLIENT_SECRET', title: 'Client secret' },
      { env: 'CUBEJS_DB_SHAREPOINT_SITE_URL', title: 'Site URL (https://tenant.sharepoint.com/sites/site)' },
      { env: 'CUBEJS_DB_SHAREPOINT_LIBRARY', title: 'Document library (Documents)' },
      { env: 'CUBEJS_DB_MS_PATH', title: 'Folder (the top by default)' },
    ],
  },
  {
    databases: [
      {
        title: 'Kaggle',
        driver: 'kaggle',
        logo: logoKaggle,
        instructions: `
The files of Kaggle datasets, each a table (<code>dataset_file</code>). Use the username and key of your kaggle.json (Settings › API › Create New Token).
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_KAGGLE_USERNAME', title: 'Username' },
      { env: 'CUBEJS_DB_KAGGLE_KEY', title: 'API key' },
      { env: 'CUBEJS_DB_KAGGLE_DATASETS', title: 'Datasets (owner/dataset or URLs, comma-separated)' },
    ],
  },
  {
    databases: [
      {
        title: 'Global Energy Monitor',
        driver: 'gem',
        logo: logoGem,
        instructions: `
The workbooks of Global Energy Monitor's trackers (CC BY 4.0, credit "Global Energy Monitor"), each sheet a table
(<code>oil_gas_extraction_tracker_field_level_main_data</code>): oil and gas fields with their location, onshore or offshore,
status, operator and production. The server fills in GEM's download form with these answers (once a week, for new releases)
and downloads the files. Sector: Academic / Research, Civil Society / NGO, Financial / Investor, Government, Industry,
Journalism / Media or Other.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_GEM_NAME', title: 'Full name' },
      { env: 'CUBEJS_DB_GEM_EMAIL', title: 'E-mail address' },
      { env: 'CUBEJS_DB_GEM_ORGANIZATION', title: 'Organization' },
      { env: 'CUBEJS_DB_GEM_SECTOR', title: 'Sector' },
      { env: 'CUBEJS_DB_GEM_COUNTRY', title: 'Country' },
      { env: 'CUBEJS_DB_GEM_USE_CASE', title: 'How do you plan to use the data? (100 characters at least)' },
      { env: 'CUBEJS_DB_GEM_TRACKERS', title: 'Trackers (oil-gas-extraction-tracker by default, comma-separated)' },
      { env: 'CUBEJS_DB_GEM_EMAIL_UPDATES', title: 'E-mail updates and newsletter (true by default)' },
    ],
  },
  {
    databases: [
      {
        title: 'Hugging Face',
        driver: 'huggingface',
        logo: logoHuggingface,
        instructions: `
Hugging Face Hub datasets, each config and split a table (<code>dataset_config_split</code>), from the Parquet files the Hub makes of every dataset. A token reads private or gated datasets.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HF_DATASETS', title: 'Datasets (owner/dataset or URLs, comma-separated)' },
      { env: 'CUBEJS_DB_HF_TOKEN', title: 'Access token (optional)' },
    ],
  },
  {
    databases: [
      {
        title: 'SAP HANA',
        driver: 'hana',
        logo: logoSap,
        instructions: `
SAP HANA over its own SQL protocol. HANA Cloud: the instance host, port 443 and SSL. On premise: the tenant's SQL port (<code>3&lt;nn&gt;15</code>; HANA Express <code>39041</code>), or the system database's port with the tenant name.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Host' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (443 with SSL, else 30015)' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_NAME', title: 'Tenant database (optional)' },
      { env: 'CUBEJS_DB_HANA_SCHEMA', title: 'Default schema (optional)' },
      { env: 'CUBEJS_DB_SSL', title: 'Use SSL (true/false)' },
    ],
  },
  {
    databases: [
      {
        title: 'SAP S/4HANA',
        driver: 'sap_s4hana',
        logo: logoSap,
        instructions: `
The entity sets of S/4HANA OData services (V2 or V4), each a table, read with a communication user. Leave the entity sets empty to read every set of the services. Data is read again every refresh period.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_SAP_URL', title: 'Service URLs (comma-separated)' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_SAP_ENTITY_SETS', title: 'Entity sets (optional, comma-separated)' },
      { env: 'CUBEJS_DB_SAP_CLIENT', title: 'sap-client (optional)' },
      { env: 'CUBEJS_DB_SAP_MAX_ROWS', title: 'Rows per set (100000)' },
      { env: 'CUBEJS_DB_SAP_REFRESH_MINUTES', title: 'Refresh every N minutes (60)' },
    ],
  },
  {
    databases: [
      {
        title: 'SAP Extractors (ODP)',
        driver: 'sap_extractors',
        logo: logoSap,
        instructions: `
Extractors (DataSources) exposed as ODP OData services (SEGW, Redefine › ODP Extraction): the <code>FactsOf…</code>, <code>AttrOf…</code> and <code>TextsOf…</code> sets, each a table. Each refresh reads them whole (no delta queue).
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_SAP_URL', title: 'ODP service URLs (comma-separated)' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_SAP_ENTITY_SETS', title: 'Entity sets (optional, comma-separated)' },
      { env: 'CUBEJS_DB_SAP_CLIENT', title: 'sap-client (optional)' },
      { env: 'CUBEJS_DB_SAP_MAX_ROWS', title: 'Rows per set (100000)' },
      { env: 'CUBEJS_DB_SAP_REFRESH_MINUTES', title: 'Refresh every N minutes (60)' },
    ],
  },
  {
    databases: [
      {
        title: 'Oracle ERP Cloud',
        driver: 'oracle_erp',
        logo: logoOracle,
        instructions: `
Oracle Fusion Cloud ERP REST resources (invoices, suppliers, journals…), each a table, read with a user that has their read privileges. A bare name is under <code>fscmRestApi/resources/latest</code>.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_ORACLE_ERP_URL', title: 'Pod URL (https://pod.fa.dc.oraclecloud.com)' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_ORACLE_ERP_RESOURCES', title: 'Resources (comma-separated)' },
      { env: 'CUBEJS_DB_ORACLE_ERP_MAX_ROWS', title: 'Rows per resource (100000)' },
      { env: 'CUBEJS_DB_ORACLE_ERP_REFRESH_MINUTES', title: 'Refresh every N minutes (60)' },
    ],
  },
  {
    databases: [
      {
        title: 'Oracle NetSuite',
        driver: 'netsuite',
        logo: logoOracle,
        instructions: `
NetSuite records through SuiteQL, each table read whole, with token-based authentication: an integration record (consumer key and secret) and an access token (token id and secret) with the SuiteAnalytics Workbook and REST Web Services permissions.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_NETSUITE_ACCOUNT', title: 'Account ID (1234567 or 1234567_SB1)' },
      { env: 'CUBEJS_DB_NETSUITE_CONSUMER_KEY', title: 'Consumer key' },
      { env: 'CUBEJS_DB_NETSUITE_CONSUMER_SECRET', title: 'Consumer secret' },
      { env: 'CUBEJS_DB_NETSUITE_TOKEN_ID', title: 'Token ID' },
      { env: 'CUBEJS_DB_NETSUITE_TOKEN_SECRET', title: 'Token secret' },
      { env: 'CUBEJS_DB_NETSUITE_TABLES', title: 'Tables (customer, transaction, item…)' },
      { env: 'CUBEJS_DB_NETSUITE_MAX_ROWS', title: 'Rows per table (100000)' },
      { env: 'CUBEJS_DB_NETSUITE_REFRESH_MINUTES', title: 'Refresh every N minutes (60)' },
    ],
  },
  {
    databases: [
      {
        title: 'Salesforce',
        driver: 'salesforce',
        logo: logoSalesforce,
        instructions: `
Salesforce objects (Account, Contact, Opportunity, custom <code>__c</code> objects…), each a table with every field read through SOQL. Login is OAuth client credentials: a Connected App with the client credentials flow enabled and a Run As user, whose access is what is read.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_SALESFORCE_URL', title: 'My Domain URL (https://acme.my.salesforce.com)' },
      { env: 'CUBEJS_DB_SALESFORCE_CLIENT_ID', title: 'Consumer key' },
      { env: 'CUBEJS_DB_SALESFORCE_CLIENT_SECRET', title: 'Consumer secret' },
      { env: 'CUBEJS_DB_SALESFORCE_OBJECTS', title: 'Objects (Account, Contact, Opportunity…)' },
      { env: 'CUBEJS_DB_SALESFORCE_MAX_ROWS', title: 'Rows per object (100000)' },
      { env: 'CUBEJS_DB_SALESFORCE_REFRESH_MINUTES', title: 'Refresh every N minutes (60)' },
    ],
  },
  {
    databases: [
      {
        title: 'SAP ASE (Sybase)',
        driver: 'sybase',
        logo: logoSap,
        instructions: `
SAP Adaptive Server Enterprise over TDS 5.0 (port <code>5000</code> by default). Each session sets <code>quoted_identifier on</code>. Paging with OFFSET and common table expressions are not available in ASE.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Host' },
      { env: 'CUBEJS_DB_PORT', title: 'Port' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_NAME', title: 'Database (optional)' },
      { env: 'CUBEJS_DB_SYBASE_SERVER', title: 'Server name (optional)' },
      { env: 'CUBEJS_DB_SYBASE_CHARSET', title: 'Character set (utf8)' },
    ],
  },
  {
    databases: [
      {
        title: 'SAP IQ (Sybase IQ)',
        driver: 'sybaseiq',
        logo: logoSap,
        instructions: `
SAP IQ over TDS 5.0 (port <code>2638</code> by default), the same client as ASE; tables are read from the SYS catalog.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Host' },
      { env: 'CUBEJS_DB_PORT', title: 'Port' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_NAME', title: 'Database (optional)' },
      { env: 'CUBEJS_DB_SYBASE_SERVER', title: 'Server name (optional)' },
      { env: 'CUBEJS_DB_SYBASE_CHARSET', title: 'Character set (utf8)' },
    ],
  },
  {
    databases: [
      {
        title: 'Teradata',
        driver: 'teradata',
        logo: logoTeradata,
        instructions: `
Teradata Vantage through the Teradata Query Service (REST, port <code>1443</code>), which ships with Vantage and VantageCloud. Set the system name the Query Service gives the database (the first one when empty). Custom granularities are not available.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_HOST', title: 'Query Service host (or https:// URL)' },
      { env: 'CUBEJS_DB_PORT', title: 'Port (1443)' },
      { env: 'CUBEJS_DB_TERADATA_SYSTEM', title: 'System name (optional)' },
      { env: 'CUBEJS_DB_USER', title: 'User' },
      { env: 'CUBEJS_DB_PASS', title: 'Password' },
      { env: 'CUBEJS_DB_NAME', title: 'Default database (optional)' },
      { env: 'CUBEJS_DB_TERADATA_INSECURE', title: 'Accept a self-signed certificate (true/false)' },
    ],
  },
  {
    databases: [
      {
        title: 'Azure Storage Account',
        driver: 'azurestorage',
        logo: logoAzureStorage,
        instructions: `
Lists the account's Blob containers and Azure Files shares, and what is at their top, as schemas and
tables. Give an access key, a SAS token in its place, or "cli" as the authentication to use the
Azure CLI login of the server's machine (Blob only, nothing stored).
With a query connection (a ClickHouse one, such as SofiaDB) it also runs SELECTs on the account's
files: azureBlobStorage('<container>', 'folder/*.parquet', 'Parquet') reads them with the
connection's credential, blob_ls('<container>', 'folder/') lists the files under a folder at every level (path,
size, last_modified; 1,000 at most), and h5_ls('<container>', 'path/file.h5') lists what an HDF5 file holds
(groups, datasets, shapes, types and attributes), read from its header only. h5_sample('<container>',
'path/file.h5', '/Acquisition/data', 5000, '2024-07-16 23:16:30', '2024-07-16 23:16:31') reads every n-th value of a
dataset (the largest when the name is empty), between two UTC times when given, a row each with its sample,
channel, value and time. h5_slice('<container>', 'path/file.h5', '/Acquisition/data', '12000:14000', '100:120')
reads a slice as it is, without thinning: each axis start:end[:step], the samples also as two UTC times
('2024-04-07 03:00:13 : 2024-04-07 03:00:14'); 15,000 values at most.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_USER', title: 'Storage account name' },
      { env: 'CUBEJS_DB_AZURE_AUTH', title: 'Authentication: key, sas or cli' },
      { env: 'CUBEJS_DB_PASS', title: 'Access key' },
      { env: 'CUBEJS_DB_AZURE_SAS_TOKEN', title: 'SAS token (instead of the key)' },
      { env: 'CUBEJS_DB_NAME', title: 'Container or share (empty for all)' },
      { env: 'CUBEJS_DB_AZURE_QUERY_CONNECTION', title: 'Query connection (ClickHouse, e.g. SofiaDB)' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Analytics 4',
        driver: 'ga4',
        logo: logoGa4,
        instructions: `
Add the service account's e-mail as Viewer in the GA4 property (Admin → Property access management). Data refreshes every hour.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_GA4_PROPERTY_ID', title: 'Property ID' },
      { env: 'CUBEJS_DB_GA4_CREDENTIALS', title: 'Service account JSON' },
      { env: 'CUBEJS_DB_GA4_DAYS', title: 'Days of history (90)' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Search Console',
        driver: 'searchconsole',
        logo: logoSearchconsole,
        instructions: `
Use a Google Cloud service account key (JSON) with the Search Console API enabled, and add the service account's e-mail as a user
of the property in Search Console (Settings → Users and permissions; Restricted is enough). The site URL is the property as
Search Console shows it: <code>https://example.com/</code> or <code>sc-domain:example.com</code>. History: up to 480 days.
Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_SEARCHCONSOLE_SITE_URL', title: 'Site URL (https://example.com/ or sc-domain:example.com)' },
      { env: 'CUBEJS_DB_SEARCHCONSOLE_CREDENTIALS', title: 'Service account JSON' },
      { env: 'CUBEJS_DB_SEARCHCONSOLE_DAYS', title: 'Days of history (90, max 480)' },
    ],
  },
  {
    databases: [
      {
        title: 'Meta (Facebook + Instagram)',
        driver: 'meta',
        logo: logoMeta,
        instructions: `
Use a token of a Business Manager system user (Business Settings → Users → System users → Generate token) with
<code>pages_read_engagement</code>, <code>pages_show_list</code>, <code>instagram_basic</code>,
<code>instagram_manage_insights</code> and <code>read_insights</code>, and assign the pages to that system user. Leave the page IDs
empty to read every page the token manages; each page's Instagram Business account is read with it. The metric lists are
optional (comma-separated); a metric Meta no longer accepts is skipped with a warning. History: up to 730 days. Data refreshes
every 6 hours. Graph API v26.0 is used (set <code>CUBEJS_DB_META_API_VERSION</code> to use another).
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_META_ACCESS_TOKEN', title: 'Access token' },
      { env: 'CUBEJS_DB_META_PAGE_IDS', title: 'Page IDs (comma-separated, empty = all)' },
      { env: 'CUBEJS_DB_META_PAGE_METRICS', title: 'Page metrics (optional)' },
      { env: 'CUBEJS_DB_META_IG_METRICS', title: 'Instagram daily metrics (optional)' },
      { env: 'CUBEJS_DB_META_IG_MEDIA_METRICS', title: 'Instagram media metrics (optional)' },
      { env: 'CUBEJS_DB_META_DAYS', title: 'Days of history (90, max 730)' },
    ],
  },
  {
    databases: [
      {
        title: 'Meta Ads',
        driver: 'metaads',
        logo: logoMetaads,
        instructions: `
Use a token of a Business Manager system user (Business Settings → Users → System users → Generate token) with
<code>ads_read</code>, and assign the ad accounts to that system user. Ad account IDs look like <code>act_123456789</code>;
leave them empty to read every account the token can see. Conversions add up the listed action types
(default <code>offsite_conversion.fb_pixel_purchase,lead,complete_registration</code>). The last 28 days are read again on each
refresh (attribution window). Changing the conversion action types starts a new history (what <code>conversions</code>
means changes; the rows of the previous list are kept, but not shown). History: up to 1095 days. Data refreshes every 6 hours.
Marketing API v26.0 is used (set <code>CUBEJS_DB_METAADS_API_VERSION</code> to use another).
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_METAADS_ACCESS_TOKEN', title: 'Access token' },
      { env: 'CUBEJS_DB_METAADS_ACCOUNT_IDS', title: 'Ad account IDs (act_…, comma-separated, empty = all)' },
      { env: 'CUBEJS_DB_METAADS_CONVERSION_ACTIONS', title: 'Conversion action types (optional)' },
      { env: 'CUBEJS_DB_METAADS_DAYS', title: 'Days of history (90, max 1095)' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Ads',
        driver: 'googleads',
        logo: logoGoogleads,
        instructions: `
Needs a developer token (Google Ads API Center, in a manager account; Basic access or higher), an OAuth client of a Google Cloud
project with the Google Ads API enabled, and a refresh token of a user with access to the accounts, granted the
<code>https://www.googleapis.com/auth/adwords</code> scope (e.g. with the OAuth Playground using your own client). Customer IDs are
the client accounts to read (<code>123-456-7890</code>, comma-separated; not manager accounts). When they are reached through a
manager account, put its ID as the login customer ID. Cost is in the account's currency. The last 14 days are read again on each
refresh. History: up to 1095 days. Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN', title: 'Developer token' },
      { env: 'CUBEJS_DB_GOOGLEADS_CLIENT_ID', title: 'OAuth client ID' },
      { env: 'CUBEJS_DB_GOOGLEADS_CLIENT_SECRET', title: 'OAuth client secret' },
      { env: 'CUBEJS_DB_GOOGLEADS_REFRESH_TOKEN', title: 'Refresh token' },
      { env: 'CUBEJS_DB_GOOGLEADS_CUSTOMER_IDS', title: 'Customer IDs (123-456-7890, comma-separated)' },
      { env: 'CUBEJS_DB_GOOGLEADS_LOGIN_CUSTOMER_ID', title: 'Login customer ID (manager account, optional)' },
      { env: 'CUBEJS_DB_GOOGLEADS_DAYS', title: 'Days of history (90, max 1095)' },
    ],
  },
  {
    databases: [
      {
        title: 'Google Business Profile',
        driver: 'gbp',
        logo: logoGbp,
        instructions: `
Needs an OAuth client of a Google Cloud project that Google has approved for the Business Profile APIs (request access in the
Business Profile APIs contact form; an unapproved project gets a quota of 0) with the My Business Account Management, Business
Information and Business Profile Performance APIs and the Google My Business API enabled, and a refresh token of a user who
manages the locations, granted the <code>https://www.googleapis.com/auth/business.manage</code> scope (e.g. with the OAuth
Playground using your own client). Leave the account and location IDs empty to read every location the user manages, or list
them (<code>accounts/123</code> or <code>123</code>; <code>locations/456</code> or <code>456</code>, comma-separated). Tables:
locations, location_daily (searches, Maps views, calls, directions, website clicks, messages, bookings), search_keywords_monthly
and reviews. The last 7 days are read again on each refresh (Google's data arrives a few days late). History: up to 540 days.
Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_GBP_CLIENT_ID', title: 'OAuth client ID' },
      { env: 'CUBEJS_DB_GBP_CLIENT_SECRET', title: 'OAuth client secret' },
      { env: 'CUBEJS_DB_GBP_REFRESH_TOKEN', title: 'Refresh token' },
      { env: 'CUBEJS_DB_GBP_ACCOUNT_IDS', title: 'Account IDs (comma-separated, empty = all)' },
      { env: 'CUBEJS_DB_GBP_LOCATION_IDS', title: 'Location IDs (comma-separated, empty = all)' },
      { env: 'CUBEJS_DB_GBP_DAYS', title: 'Days of history (540, max 540)' },
    ],
  },
  {
    databases: [
      {
        title: 'LinkedIn',
        driver: 'linkedin',
        logo: logoLinkedin,
        instructions: `
Create an app in the LinkedIn Developer Portal with the Community Management API (organization pages) and/or the Advertising API
(ads) products. Generate a token of a member who is an admin of the pages and has access to the ad accounts, with
<code>r_organization_admin</code> (or <code>rw_organization_admin</code>) and/or <code>r_ads</code> and <code>r_ads_reporting</code>.
Paste the access token (it expires after 60 days), or the app's client ID and secret with a refresh token so a new access token is
requested automatically. Organization IDs are the numbers in the page admin URL (<code>linkedin.com/company/12345/admin</code>);
ad account IDs are in Campaign Manager. Fill in either kind or both. On each refresh the last 7 days of page statistics and the
last 30 days of ad performance (LinkedIn's conversion window) are read again. History: up to 365 days (page statistics: 360). Leave
the API version empty unless LinkedIn says the version is no longer active. Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_LINKEDIN_ACCESS_TOKEN', title: 'Access token' },
      { env: 'CUBEJS_DB_LINKEDIN_CLIENT_ID', title: 'Client ID (refresh, optional)' },
      { env: 'CUBEJS_DB_LINKEDIN_CLIENT_SECRET', title: 'Client secret (refresh, optional)' },
      { env: 'CUBEJS_DB_LINKEDIN_REFRESH_TOKEN', title: 'Refresh token (optional)' },
      { env: 'CUBEJS_DB_LINKEDIN_ORGANIZATION_IDS', title: 'Organization IDs (comma-separated)' },
      { env: 'CUBEJS_DB_LINKEDIN_AD_ACCOUNT_IDS', title: 'Ad account IDs (comma-separated)' },
      { env: 'CUBEJS_DB_LINKEDIN_DAYS', title: 'Days of history (90, max 365)' },
      { env: 'CUBEJS_DB_LINKEDIN_API_VERSION', title: 'API version (YYYYMM, optional)' },
    ],
  },
  {
    databases: [
      {
        title: 'Criteo',
        driver: 'criteo',
        logo: logoCriteo,
        instructions: `
Create an app in the Criteo Developer Portal with the Analytics and Campaigns read scopes and have an advertiser grant it access;
paste its client ID and secret. Leave the advertiser IDs empty to read every advertiser the app was given. Tables: advertisers,
campaigns and ad_set_daily (displays, clicks, cost, visits, sales and revenue per ad set and day, in the chosen currency).
On each refresh the last 30 days are read again (Criteo attributes sales up to 30 days after the click). History: up to 730 days.
Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_CRITEO_CLIENT_ID', title: 'Client ID' },
      { env: 'CUBEJS_DB_CRITEO_CLIENT_SECRET', title: 'Client secret' },
      { env: 'CUBEJS_DB_CRITEO_ADVERTISER_IDS', title: 'Advertiser IDs (comma-separated, empty for all)' },
      { env: 'CUBEJS_DB_CRITEO_CURRENCY', title: 'Currency (USD)' },
      { env: 'CUBEJS_DB_CRITEO_DAYS', title: 'Days of history (90, max 730)' },
      { env: 'CUBEJS_DB_CRITEO_API_VERSION', title: 'API version (2026-01)' },
    ],
  },
  {
    databases: [
      {
        title: 'TikTok',
        driver: 'tiktok',
        logo: logoTiktok,
        instructions: `
Ads: create an app in the TikTok API for Business developer portal with the Ads Management and Reporting scopes,
have an advertiser admin authorize it and paste the long-lived access token; advertiser IDs are in TikTok Ads Manager (comma-separated).
Account (optional): for a TikTok business account's daily followers, profile and video views and its videos, set the
account's ID (its open ID) and either an Accounts API access token or the app ID, app secret and a refresh token so a new token is
requested automatically. Fill in either kind or both. On each refresh the last 28 days of ad performance (TikTok's longest click
attribution window) and the last 7 days of account metrics are read again. History: up to 365 days of ads (the account: 59 days, inside TikTok's 60-day limit).
Spend is in the advertiser's currency (see the advertisers table). A new ads token starts a new cache, which re-reads the history.
Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_TIKTOK_ACCESS_TOKEN', title: 'Ads access token' },
      { env: 'CUBEJS_DB_TIKTOK_ADVERTISER_IDS', title: 'Advertiser IDs (comma-separated)' },
      { env: 'CUBEJS_DB_TIKTOK_BUSINESS_ID', title: 'Business account ID (optional)' },
      { env: 'CUBEJS_DB_TIKTOK_BUSINESS_ACCESS_TOKEN', title: 'Business account access token (optional)' },
      { env: 'CUBEJS_DB_TIKTOK_APP_ID', title: 'App ID (refresh, optional)' },
      { env: 'CUBEJS_DB_TIKTOK_APP_SECRET', title: 'App secret (refresh, optional)' },
      { env: 'CUBEJS_DB_TIKTOK_REFRESH_TOKEN', title: 'Refresh token (optional)' },
      { env: 'CUBEJS_DB_TIKTOK_DAYS', title: 'Days of history (90, max 365)' },
    ],
  },
  {
    databases: [
      {
        title: 'Threads',
        driver: 'threads',
        logo: logoThreads,
        instructions: `
Create a Meta app with the Threads use case and the <code>threads_basic</code> and <code>threads_manage_insights</code> permissions,
have the Threads account authorize it and exchange its token for a long-lived one (it lasts 60 days). Paste that token while it is
valid: it is renewed automatically (<code>th_refresh_token</code>) on the first refresh (a token less than a day old is renewed on a
later one) and again when half of its lifetime has passed, and the renewed token is kept on the server. The user ID is optional (empty: the token's own user, from <code>/me</code>). Tables: profile (username,
followers), user_daily (views, likes, replies, reposts, quotes) and posts (with each post's views, likes, replies, reposts, quotes
and shares). The last 7 days are read again on each refresh. History: up to 730 days, never before 2024-04-13 (when Threads
insights start). Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_THREADS_ACCESS_TOKEN', title: 'Long-lived access token' },
      { env: 'CUBEJS_DB_THREADS_USER_ID', title: 'Threads user ID (optional, empty = the token\'s user)' },
      { env: 'CUBEJS_DB_THREADS_DAYS', title: 'Days of history (90, max 730)' },
    ],
  },
  {
    databases: [
      {
        title: 'WhatsApp Business',
        driver: 'whatsapp',
        logo: logoWhatsapp,
        instructions: `
In Meta Business Settings, create a system user, give it the WhatsApp Business accounts (WABAs) to read and generate a token with
the <code>whatsapp_business_management</code> permission. Paste that token and the WABA IDs (comma-separated; each is in WhatsApp
Manager, account settings). Tables: phone_numbers (display number, verified name, quality, messaging limit), templates (name,
language, category, status), message_daily (messages sent and delivered per phone number), pricing_daily (volume and cost per
country, pricing category and type) and template_daily (sent, delivered, read and clicked per template). Template analytics must be
confirmed once for each WABA (in WhatsApp Manager, or <code>POST /&lt;WABA_ID&gt;?is_enabled_for_insights=true</code>); until then
template_daily stays empty. The last 7 days are read again on each refresh. History: up to 365 days (template analytics: 90 days).
Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_WHATSAPP_ACCESS_TOKEN', title: 'System user access token' },
      { env: 'CUBEJS_DB_WHATSAPP_WABA_IDS', title: 'WhatsApp Business account IDs (comma-separated)' },
      { env: 'CUBEJS_DB_WHATSAPP_DAYS', title: 'Days of history (90, max 364)' },
    ],
  },
  {
    databases: [
      {
        title: 'Pinterest',
        driver: 'pinterest',
        logo: logoPinterest,
        instructions: `
Create an app at developers.pinterest.com, have the Pinterest account authorize it with the <code>user_accounts:read</code>,
<code>pins:read</code>, <code>boards:read</code> and <code>ads:read</code> scopes and paste the app ID, the app secret and the
refresh token. The access token comes from <code>/v5/oauth/token</code> and is renewed automatically; Pinterest rotates the refresh
token on each renewal and the newest one is kept on the server (or paste an access token alone, used as it is). Ad account IDs are
optional (empty: every ad account the token can read). Tables: user_daily (impressions, saves, pin clicks, outbound clicks,
engagements), pins (created, title, link, board), ad_accounts, campaigns and campaign_daily (spend in the account's currency,
impressions, clicks, conversions, checkout value). The ad tables stay empty without an ad account. The last 7 days are read again on
each refresh. History: up to 90 days (Pinterest's analytics limit). Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_PINTEREST_CLIENT_ID', title: 'App ID' },
      { env: 'CUBEJS_DB_PINTEREST_CLIENT_SECRET', title: 'App secret' },
      { env: 'CUBEJS_DB_PINTEREST_REFRESH_TOKEN', title: 'Refresh token' },
      { env: 'CUBEJS_DB_PINTEREST_ACCESS_TOKEN', title: 'Access token (optional, instead of the three above)' },
      { env: 'CUBEJS_DB_PINTEREST_AD_ACCOUNT_IDS', title: 'Ad account IDs (optional, comma-separated, empty = all)' },
      { env: 'CUBEJS_DB_PINTEREST_DAYS', title: 'Days of history (90, max 90)' },
    ],
  },
  {
    databases: [
      {
        title: 'Microsoft Advertising',
        driver: 'microsoftads',
        logo: logoMicrosoftads,
        instructions: `
Request a developer token in the Microsoft Advertising Developer Portal (developers.ads.microsoft.com). Register an app in the
Azure portal (App registrations; for a server, a web app with a client secret), have a user of the ad accounts consent with the
<code>https://ads.microsoft.com/msads.manage</code> and <code>offline_access</code> scopes, and paste the app (client) ID, the
client secret (empty for a public/native app), the refresh token, the customer ID (the manager account) and the account IDs
(both in the Microsoft Advertising URL, <code>cid</code> and <code>aid</code>). The access token is renewed automatically;
Microsoft rotates the refresh token and the newest one is kept on the server. Tables: campaigns, campaign_daily and keyword_daily
(impressions, clicks, spend and revenue in the account's currency, conversions), from asynchronous reports: each report is waited
for at most the report wait (600 s), then retried on the next refresh. The last 14 days are read again on each refresh. History:
up to 1095 days (Microsoft keeps 36 months of daily data). Data refreshes every 6 hours.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN', title: 'Developer token' },
      { env: 'CUBEJS_DB_MICROSOFTADS_CLIENT_ID', title: 'App (client) ID' },
      { env: 'CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET', title: 'Client secret (optional, web apps)' },
      { env: 'CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN', title: 'Refresh token' },
      { env: 'CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID', title: 'Customer ID (manager account)' },
      { env: 'CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS', title: 'Account IDs (comma-separated)' },
      { env: 'CUBEJS_DB_MICROSOFTADS_DAYS', title: 'Days of history (90, max 1095)' },
      { env: 'CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS', title: 'Report wait in seconds (600)' },
    ],
  },
  {
    databases: [
      {
        title: 'YouTube',
        driver: 'youtube',
        logo: logoYoutube,
        instructions: `
The API key (Google Cloud, with the YouTube Data API v3 enabled) reads the public data of the channels: channels, videos and a
daily snapshot of each video's views, likes and comments. Channel IDs start with <code>UC</code>, comma-separated.
For the daily Analytics tables (<code>channel_daily</code>, <code>video_daily</code>), also fill in the OAuth client ID, client
secret and a refresh token of the channel owner, granted for <code>https://www.googleapis.com/auth/yt-analytics.readonly</code>
(for example in the OAuth 2.0 Playground with your own client). Data refreshes every hour.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_YOUTUBE_API_KEY', title: 'API key' },
      { env: 'CUBEJS_DB_YOUTUBE_CHANNEL_IDS', title: 'Channel IDs (UC…, comma-separated)' },
      { env: 'CUBEJS_DB_YOUTUBE_CLIENT_ID', title: 'OAuth client ID (Analytics, optional)' },
      { env: 'CUBEJS_DB_YOUTUBE_CLIENT_SECRET', title: 'OAuth client secret (Analytics, optional)' },
      { env: 'CUBEJS_DB_YOUTUBE_REFRESH_TOKEN', title: 'Refresh token (Analytics, optional)' },
    ],
  },
  {
    databases: [
      {
        title: 'AVEVA PI (PI Web API)',
        driver: 'piwebapi',
        logo: logoPiwebapi,
        instructions: `
Reads a PI Data Archive through PI Web API as tables of the <code>pi</code> schema: <code>points</code> (the tags the
filters match, with their descriptor, type and units), <code>snapshot</code> (each tag's current value),
<code>recorded</code> (the archived values) and <code>interpolated</code> (one value per interval). The first refresh
reads the last days of history; later ones only what is new. Refreshed every 15 minutes.
Authentication: <code>basic</code> (a domain user and password), <code>bearer</code> (an access token from AVEVA Identity
or your identity provider) or <code>kerberos</code> (a keytab on the server's machine, its first principal; it needs
/etc/krb5.conf for the domain). Tags are names or PI name filters, comma-separated (<code>SINUSOID, BA:*.1</code>); 500 tags at most.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_PI_URL', title: 'PI Web API URL (https://host/piwebapi)' },
      { env: 'CUBEJS_DB_PI_AUTH', title: 'Authentication: basic, bearer or kerberos' },
      { env: 'CUBEJS_DB_USER', title: 'User (basic: DOMAIN\\user)' },
      { env: 'CUBEJS_DB_PASS', title: 'Password (basic)' },
      { env: 'CUBEJS_DB_PI_TOKEN', title: 'Access token (bearer)' },
      { env: 'CUBEJS_DB_PI_KEYTAB', title: 'Keytab path on the server (kerberos)' },
      { env: 'CUBEJS_DB_PI_DATA_SERVER', title: 'Data Archive (empty: the first)' },
      { env: 'CUBEJS_DB_PI_TAGS', title: 'Tags or name filters, comma-separated' },
      { env: 'CUBEJS_DB_PI_DAYS', title: 'Days of history read the first time (7)' },
      { env: 'CUBEJS_DB_PI_INTERVAL', title: 'Interpolation interval (1h)' },
      { env: 'CUBEJS_DB_PI_VERIFY_TLS', title: 'Verify the TLS certificate (true/false)' },
    ],
  },
  {
    databases: [{ title: 'Druid', driver: 'druid', logo: logoDruid }],
    settings: [{ env: 'CUBEJS_DB_URL', title: 'URL' }, ...BASE_CRED],
  },
  {
    databases: [
      {
        title: 'Google Cloud Storage',
        driver: 'gcs',
        logo: connectorLogo('gcs', '#4285F4', 'GCS'),
        instructions: `
Each folder of the bucket is a table, as with Amazon S3, through Cloud Storage's S3-compatible XML API: create an
<b>HMAC key</b> (Cloud Storage → Settings → Interoperability) for a service account that can read the bucket.
Leave the bucket empty to list every bucket of the project.
    `,
      },
    ],
    settings: [
      { env: 'CUBEJS_DB_NAME', title: 'Bucket' },
      { env: 'CUBEJS_DB_USER', title: 'HMAC access ID' },
      { env: 'CUBEJS_DB_PASS', title: 'HMAC secret' },
      { env: 'CUBEJS_DB_HOST', title: 'Endpoint (empty for https://storage.googleapis.com)' },
    ],
  },
  ...restConnectorGroups(),
];

export default envVarsDbMap;
