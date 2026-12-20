//! `DriverFactory`: instantiates a driver from a `CUBEJS_DB_TYPE` value.

use std::sync::Arc;

use crate::bigquery::{BigQueryConfig, BigQueryDriver};
use crate::clickhouse::{ClickHouseConfig, ClickHouseDriver};
use crate::config::{DriverConfig, EnvSource, ProcessEnv};
use crate::cubestore::{CubeStoreConfig, CubeStoreDriver};
use crate::driver::Driver;
use crate::druid::{DruidConfig, DruidDriver};
use crate::error::{DriverError, Result};
use crate::firebolt::{FireboltConfig, FireboltDriver};
use crate::mssql::{MsSqlConfig, MsSqlDriver};
use crate::mysql::{MySqlConfig, MySqlDriver};
use crate::postgres::{PostgresConfig, PostgresDriver};
use crate::redshift::{RedshiftConfig, RedshiftDriver};
use crate::snowflake::{SnowflakeConfig, SnowflakeDriver};

/// Every `CUBEJS_DB_TYPE` known to the Node.js server
/// (`packages/cubejs-server-core/src/core/DriverDependencies.ts`).
pub const KNOWN_DB_TYPES: &[&str] = &[
    "postgres",
    "mysql",
    "mysqlauroraserverless",
    "mssql",
    "athena",
    "jdbc",
    "mongobi",
    "bigquery",
    "redshift",
    "clickhouse",
    // SAP HANA over its own SQL protocol (`hana`).
    "hana",
    // SAP ASE and SAP IQ (Sybase) over TDS 5.0 (`sybase`).
    "sybase",
    "sybaseiq",
    // Teradata through its Query Service (`teradata`).
    "teradata",
    // SofiaDB speaks ClickHouse's HTTP protocol and SQL: the ClickHouse driver.
    "sofiadb",
    "crate",
    "firebolt",
    "hive",
    "snowflake",
    "prestodb",
    "trino",
    "oracle",
    "sqlite",
    "dremio",
    "druid",
    "duckdb",
    "minio",
    // Amazon S3 and Apache Ozone (its S3 gateway): the MinIO driver.
    "s3",
    "ozone",
    // Ceph's RADOS Gateway (its S3 API): the MinIO driver.
    "ceph",
    // Workbooks, CSV, Parquet and JSON in a server folder or at a URL
    // (`files::local`).
    "excel",
    // An FTP or SFTP server's files: each file a table, or each folder
    // (`*folders`) (`files::ftp`, `files::sftp`).
    "ftp",
    "ftpfolders",
    "sftp",
    "sftpfolders",
    // Google Drive (each file or each folder a table), Google Sheets (each
    // sheet), OneDrive and SharePoint (Microsoft Graph), Kaggle datasets
    // (`files::gdrive`, `files::msgraph`, `files::kaggle`).
    "gdrive",
    "gdrivefolders",
    "gsheets",
    "onedrive",
    "onedrivefolders",
    "sharepoint",
    "sharepointfolders",
    "kaggle",
    // Global Energy Monitor's trackers, each sheet a table (`files::gem`).
    "gem",
    // Hugging Face datasets, each config and split a table
    // (`files::huggingface`).
    "huggingface",
    // ERP data as tables: SAP S/4HANA and SAP extractors (OData), Oracle
    // ERP Cloud (REST) and NetSuite (SuiteQL) (`files::odata`,
    // `files::oracle_erp`, `files::netsuite`).
    "sap_s4hana",
    "sap_extractors",
    "oracle_erp",
    "netsuite",
    // Salesforce objects through SOQL (`files::salesforce`).
    "salesforce",
    // Google Cloud Storage through its S3-compatible API (`minio`).
    "gcs",
    // An Azure Storage Account's containers and file shares, listed only
    // (`azure_storage`).
    "azurestorage",
    // Google Analytics 4 reports as tables (`api::ga4`).
    "ga4",
    // YouTube channels, videos and Analytics as tables (`api::youtube`).
    "youtube",
    // Google Search Console search performance as tables (`api::searchconsole`).
    "searchconsole",
    // AVEVA PI tags and values through PI Web API, as tables (`api::piwebapi`).
    "piwebapi",
    // Facebook Pages and Instagram Business accounts as tables (`api::meta::pages`).
    "meta",
    // Meta ad accounts (Marketing API) as tables (`api::meta::ads`).
    "metaads",
    // Google Ads campaigns and daily performance as tables (`api::googleads`).
    "googleads",
    // LinkedIn organization pages and ad accounts as tables (`api::linkedin`).
    "linkedin",
    // TikTok advertisers and a business account as tables (`api::tiktok`).
    "tiktok",
    // Criteo advertisers, campaigns and daily ad set statistics as tables
    // (`api::criteo`).
    "criteo",
    // Google Business Profile locations, daily metrics, search keywords and
    // reviews as tables (`api::gbp`).
    "gbp",
    // A Threads profile, its daily insights and posts as tables
    // (`api::threads`).
    "threads",
    // WhatsApp Business accounts' phone numbers, templates and daily
    // messaging, pricing and template analytics as tables
    // (`api::meta::whatsapp`).
    "whatsapp",
    // A Pinterest user's daily analytics and pins, and its ad accounts'
    // campaigns and daily campaign analytics, as tables
    // (`api::pinterest`).
    "pinterest",
    // Microsoft Advertising accounts' campaigns and daily campaign and
    // keyword performance reports as tables (`api::microsoftads`).
    "microsoftads",
    "cubestore",
    "ksql",
    "questdb",
    "materialize",
    "vertica",
    "pinot",
    "databricks-jdbc",
    // A federated data source: DataFusion over the organization's
    // connections (`federation::FederatedDriver`).
    "federated",
];

/// Database types with a Rust implementation.
pub const IMPLEMENTED_DB_TYPES: &[&str] = &[
    "postgres",
    "mysql",
    "clickhouse",
    "sofiadb",
    "cubestore",
    "bigquery",
    "snowflake",
    "mssql",
    "redshift",
    "druid",
    "firebolt",
    #[cfg(feature = "cratedb")]
    "crate",
    #[cfg(feature = "materialize")]
    "materialize",
    #[cfg(feature = "questdb")]
    "questdb",
    #[cfg(feature = "vertica")]
    "vertica",
    #[cfg(feature = "mongobi")]
    "mongobi",
    #[cfg(feature = "prestodb")]
    "prestodb",
    #[cfg(feature = "trino")]
    "trino",
    #[cfg(feature = "pinot")]
    "pinot",
    #[cfg(feature = "athena")]
    "athena",
    #[cfg(feature = "mysqlauroraserverless")]
    "mysqlauroraserverless",
    #[cfg(feature = "dremio")]
    "dremio",
    #[cfg(feature = "ksql")]
    "ksql",
    #[cfg(feature = "databricks")]
    "databricks-jdbc",
    #[cfg(feature = "hive")]
    "hive",
    #[cfg(feature = "oracle")]
    "oracle",
    #[cfg(feature = "sqlite")]
    "sqlite",
    #[cfg(feature = "duckdb")]
    "duckdb",
    #[cfg(feature = "minio")]
    "minio",
    #[cfg(feature = "minio")]
    "s3",
    #[cfg(feature = "minio")]
    "ozone",
    #[cfg(feature = "minio")]
    "ceph",
    #[cfg(feature = "minio")]
    "gcs",
    #[cfg(feature = "azurestorage")]
    "azurestorage",
    #[cfg(feature = "excel")]
    "excel",
    #[cfg(feature = "hana")]
    "hana",
    #[cfg(feature = "sybase")]
    "sybase",
    #[cfg(feature = "sybase")]
    "sybaseiq",
    #[cfg(feature = "teradata")]
    "teradata",
    #[cfg(feature = "ftp")]
    "ftp",
    #[cfg(feature = "ftp")]
    "ftpfolders",
    #[cfg(feature = "sftp")]
    "sftp",
    #[cfg(feature = "sftp")]
    "sftpfolders",
    #[cfg(feature = "gdrive")]
    "gdrive",
    #[cfg(feature = "gdrive")]
    "gdrivefolders",
    #[cfg(feature = "gdrive")]
    "gsheets",
    #[cfg(feature = "msgraph")]
    "onedrive",
    #[cfg(feature = "msgraph")]
    "onedrivefolders",
    #[cfg(feature = "msgraph")]
    "sharepoint",
    #[cfg(feature = "msgraph")]
    "sharepointfolders",
    #[cfg(feature = "kaggle")]
    "kaggle",
    #[cfg(feature = "gem")]
    "gem",
    #[cfg(feature = "huggingface")]
    "huggingface",
    #[cfg(feature = "erp")]
    "sap_s4hana",
    #[cfg(feature = "erp")]
    "sap_extractors",
    #[cfg(feature = "erp")]
    "oracle_erp",
    #[cfg(feature = "erp")]
    "netsuite",
    #[cfg(feature = "erp")]
    "salesforce",
    #[cfg(feature = "ga4")]
    "ga4",
    #[cfg(feature = "youtube")]
    "youtube",
    #[cfg(feature = "searchconsole")]
    "searchconsole",
    #[cfg(feature = "piwebapi")]
    "piwebapi",
    #[cfg(feature = "meta")]
    "meta",
    #[cfg(feature = "metaads")]
    "metaads",
    #[cfg(feature = "googleads")]
    "googleads",
    #[cfg(feature = "linkedin")]
    "linkedin",
    #[cfg(feature = "tiktok")]
    "tiktok",
    #[cfg(feature = "criteo")]
    "criteo",
    #[cfg(feature = "gbp")]
    "gbp",
    #[cfg(feature = "threads")]
    "threads",
    #[cfg(feature = "whatsapp")]
    "whatsapp",
    #[cfg(feature = "pinterest")]
    "pinterest",
    #[cfg(feature = "microsoftads")]
    "microsoftads",
    #[cfg(feature = "federation")]
    "federated",
];

/// Why `DriverFactory::create` does not build a `federated` driver.
pub const FEDERATED_NEEDS_SOURCES: &str =
    "Federação: use FederatedDriver::new com as conexões de origem";

/// Why the generic `jdbc` type is gone: it loads JDBC jars into a JVM, which
/// the pure-Rust server does not embed. Every database its presets covered
/// (`supported-drivers.ts`) has a native driver.
pub const JDBC_DROPPED_REASON: &str = "the generic JDBC driver needs a Java runtime. \
Use the native driver instead: CUBEJS_DB_TYPE=mysql, athena or hive \
(hive also serves Spark SQL through the Spark Thrift server), or \
databricks-jdbc for Databricks";

/// The connectors of the REST catalog (`files::rest`, `connectors.json`):
/// known as every other type is, implemented when the `rest` feature is.
pub const REST_DB_TYPES: &[&str] = &include!("../../rest_db_types.in");

/// Every known type: [`KNOWN_DB_TYPES`] and then [`REST_DB_TYPES`].
pub fn all_known_db_types() -> impl Iterator<Item = &'static str> {
    KNOWN_DB_TYPES.iter().chain(REST_DB_TYPES.iter()).copied()
}

/// Creates drivers by database type.
#[derive(Debug, Default, Clone, Copy)]
pub struct DriverFactory;

impl DriverFactory {
    /// Whether `db_type` is a valid Cube driver name (implemented or not).
    pub fn is_known(db_type: &str) -> bool {
        KNOWN_DB_TYPES.contains(&db_type) || REST_DB_TYPES.contains(&db_type)
    }

    /// Whether `db_type` has a Rust implementation.
    pub fn is_implemented(db_type: &str) -> bool {
        IMPLEMENTED_DB_TYPES.contains(&db_type) || (cfg!(feature = "rest") && REST_DB_TYPES.contains(&db_type))
    }

    /// Instantiates the driver for `db_type` with `config`.
    ///
    /// Returns [`DriverError::UnsupportedDriver`] for known-but-unported
    /// types and [`DriverError::UnknownDriver`] for anything else.
    pub fn create(db_type: &str, config: DriverConfig) -> Result<Arc<dyn Driver>> {
        Self::create_with_env(db_type, config, &ProcessEnv)
    }

    /// [`DriverFactory::create`], with the connector-specific settings
    /// (`CUBEJS_DB_SNOWFLAKE_ACCOUNT`, `CUBEJS_AWS_KEY`, ...) read from `env`
    /// rather than the process environment.
    pub fn create_with_env(
        db_type: &str,
        config: DriverConfig,
        env: &dyn EnvSource,
    ) -> Result<Arc<dyn Driver>> {
        match db_type {
            "postgres" => {
                let driver = PostgresDriver::new(PostgresConfig::from_driver_config(config))?;
                Ok(Arc::new(driver))
            }
            "mysql" => {
                let driver = MySqlDriver::new(MySqlConfig::from_driver_config(config))?;
                Ok(Arc::new(driver))
            }
            "clickhouse" | "sofiadb" => {
                let driver = ClickHouseDriver::new(ClickHouseConfig::from_driver_config(config))?;
                Ok(Arc::new(driver))
            }
            "bigquery" => {
                let mut bigquery = BigQueryConfig::from_driver_config(config);
                bigquery.apply_env_source(env)?;
                Ok(Arc::new(BigQueryDriver::new(bigquery)?))
            }
            "snowflake" => {
                let mut snowflake = SnowflakeConfig::from_driver_config(config);
                snowflake.apply_env_source(env)?;
                Ok(Arc::new(SnowflakeDriver::new(snowflake)?))
            }
            "mssql" => {
                let mut mssql = MsSqlConfig::from_driver_config(config);
                mssql.apply_env_source(env);
                Ok(Arc::new(MsSqlDriver::new(mssql)?))
            }
            "redshift" => {
                let mut redshift = RedshiftConfig::from_driver_config(config);
                redshift.apply_env_source(env);
                Ok(Arc::new(RedshiftDriver::new(redshift)?))
            }
            "druid" => {
                let druid = DruidConfig::from_driver_config(config)?;
                Ok(Arc::new(DruidDriver::new(druid)?))
            }
            "firebolt" => {
                let mut firebolt = FireboltConfig::from_driver_config(config);
                firebolt.apply_env_source(env);
                Ok(Arc::new(FireboltDriver::new(firebolt)?))
            }
            // Cube Store is configured through CUBEJS_CUBESTORE_*, not
            // CUBEJS_DB_*; `config` only carries the shared driver knobs.
            "cubestore" => {
                let driver = CubeStoreDriver::new(CubeStoreConfig {
                    driver: config,
                    ..CubeStoreConfig::from_env()?
                })?;
                Ok(Arc::new(driver))
            }
            #[cfg(feature = "cratedb")]
            "crate" => Ok(Arc::new(crate::crate_db::CrateDriver::new(
                crate::crate_db::CrateConfig::from_driver_config(config),
            )?)),
            #[cfg(feature = "materialize")]
            "materialize" => {
                let mut materialize =
                    crate::materialize::MaterializeConfig::from_driver_config(config);
                materialize.apply_env_source(env);
                Ok(Arc::new(crate::materialize::MaterializeDriver::new(
                    materialize,
                )?))
            }
            #[cfg(feature = "questdb")]
            "questdb" => Ok(Arc::new(crate::questdb::QuestDriver::new(
                crate::questdb::QuestConfig::from_driver_config(config),
            )?)),
            #[cfg(feature = "vertica")]
            "vertica" => Ok(Arc::new(crate::vertica::VerticaDriver::new(
                crate::vertica::VerticaConfig::from_driver_config(config),
            )?)),
            #[cfg(feature = "mongobi")]
            "mongobi" => Ok(Arc::new(crate::mongobi::MongoBiDriver::new(
                crate::mongobi::MongoBiConfig::from_driver_config(config),
            )?)),
            #[cfg(feature = "prestodb")]
            "prestodb" => {
                let mut presto = crate::prestodb::PrestoConfig::from_driver_config(
                    config,
                    crate::prestodb::Engine::Presto,
                );
                presto.apply_env_source(env)?;
                Ok(Arc::new(crate::prestodb::PrestoDriver::new(presto)?))
            }
            #[cfg(feature = "trino")]
            "trino" => {
                let mut trino = crate::trino::trino_config_from_driver_config(config);
                trino.apply_env_source(env)?;
                Ok(Arc::new(crate::trino::TrinoDriver::new(trino)?))
            }
            #[cfg(feature = "pinot")]
            "pinot" => {
                let mut pinot = crate::pinot::PinotConfig::from_driver_config(config);
                pinot.apply_env_source(env)?;
                Ok(Arc::new(crate::pinot::PinotDriver::new(pinot)?))
            }
            #[cfg(feature = "athena")]
            "athena" => {
                let mut athena = crate::athena::AthenaConfig::from_driver_config(config);
                athena.apply_env_source(env)?;
                Ok(Arc::new(crate::athena::AthenaDriver::new(athena)?))
            }
            #[cfg(feature = "mysqlauroraserverless")]
            "mysqlauroraserverless" => {
                use crate::mysql_aurora_serverless::{
                    AuroraServerlessMySqlConfig, AuroraServerlessMySqlDriver,
                };
                let mut aurora = AuroraServerlessMySqlConfig::from_driver_config(config);
                aurora.apply_env_source(env)?;
                Ok(Arc::new(AuroraServerlessMySqlDriver::new(aurora)?))
            }
            #[cfg(feature = "dremio")]
            "dremio" => {
                let mut dremio = crate::dremio::DremioConfig::from_driver_config(config);
                dremio.apply_env_source(env)?;
                Ok(Arc::new(crate::dremio::DremioDriver::new(dremio)?))
            }
            #[cfg(feature = "ksql")]
            "ksql" => {
                let mut ksql = crate::ksql::KsqlConfig::from_driver_config(config);
                ksql.apply_env_source(env)?;
                Ok(Arc::new(crate::ksql::KsqlDriver::new(ksql)?))
            }
            #[cfg(feature = "databricks")]
            "databricks-jdbc" => {
                let mut databricks =
                    crate::databricks::DatabricksConfig::from_driver_config(config);
                databricks.apply_env_source(env)?;
                Ok(Arc::new(crate::databricks::DatabricksDriver::new(
                    databricks,
                )?))
            }
            #[cfg(feature = "hive")]
            "hive" => {
                let mut hive = crate::hive::HiveConfig::from_driver_config(config);
                hive.apply_env_source(env)?;
                Ok(Arc::new(crate::hive::HiveDriver::new(hive)?))
            }
            #[cfg(feature = "oracle")]
            "oracle" => Ok(Arc::new(crate::oracle::OracleDriver::new(
                crate::oracle::OracleConfig::from_driver_config(config),
            )?)),
            #[cfg(feature = "sqlite")]
            "sqlite" => Ok(Arc::new(crate::sqlite::SqliteDriver::new(
                crate::sqlite::SqliteConfig::from_driver_config(config),
            )?)),
            #[cfg(feature = "duckdb")]
            "duckdb" => {
                let mut duckdb = crate::duckdb::DuckDbConfig::from_driver_config(config);
                duckdb.apply_env_source(env)?;
                Ok(Arc::new(crate::duckdb::DuckDbDriver::new(duckdb)?))
            }
            #[cfg(feature = "minio")]
            "minio" | "s3" | "ozone" | "ceph" | "gcs" => {
                let flavor = match db_type {
                    "s3" => crate::minio::StoreFlavor::S3,
                    "gcs" => crate::minio::StoreFlavor::Gcs,
                    "ozone" => crate::minio::StoreFlavor::Ozone,
                    "ceph" => crate::minio::StoreFlavor::Ceph,
                    _ => crate::minio::StoreFlavor::Minio,
                };
                Ok(Arc::new(crate::minio::MinioDriver::new(
                    crate::minio::MinioConfig::from_env_source_as(config, env, flavor)?,
                )?))
            }
            #[cfg(feature = "excel")]
            "excel" => {
                let remote = crate::files::local::LocalRemote::new(
                    crate::files::local::LocalConfig::from_env_source(&config, env)?,
                )?;
                let options = crate::files::FilesOptions::from_env("excel", crate::files::Layout::Files, env)?;
                Ok(Arc::new(crate::files::FilesDriver::new(config, Arc::new(remote), options)?))
            }
            #[cfg(feature = "ftp")]
            "ftp" | "ftpfolders" => {
                let remote = crate::files::ftp::FtpRemote::new(crate::files::ftp::FtpConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "ftp", db_type, env)
            }
            #[cfg(feature = "sftp")]
            "sftp" | "sftpfolders" => {
                let remote = crate::files::sftp::SftpRemote::new(crate::files::sftp::SftpConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "sftp", db_type, env)
            }
            #[cfg(feature = "gdrive")]
            "gdrive" | "gdrivefolders" => {
                let remote = crate::files::gdrive::DriveRemote::new(crate::files::gdrive::DriveConfig::drive(&config, env)?);
                files_driver(config, remote, "gdrive", db_type, env)
            }
            #[cfg(feature = "gdrive")]
            "gsheets" => {
                let remote = crate::files::gdrive::DriveRemote::new(crate::files::gdrive::DriveConfig::sheets(&config, env)?);
                files_driver(config, remote, "gsheets", db_type, env)
            }
            #[cfg(feature = "msgraph")]
            "onedrive" | "onedrivefolders" => {
                let remote = crate::files::msgraph::GraphRemote::new(crate::files::msgraph::GraphConfig::onedrive(&config, env)?);
                files_driver(config, remote, "onedrive", db_type, env)
            }
            #[cfg(feature = "msgraph")]
            "sharepoint" | "sharepointfolders" => {
                let remote = crate::files::msgraph::GraphRemote::new(crate::files::msgraph::GraphConfig::sharepoint(&config, env)?);
                files_driver(config, remote, "sharepoint", db_type, env)
            }
            #[cfg(feature = "kaggle")]
            "kaggle" => {
                let remote = crate::files::kaggle::KaggleRemote::new(crate::files::kaggle::KaggleConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "kaggle", db_type, env)
            }
            #[cfg(feature = "gem")]
            "gem" => {
                let remote = crate::files::gem::GemRemote::new(crate::files::gem::GemConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "gem", db_type, env)
            }
            #[cfg(feature = "teradata")]
            "teradata" => Ok(Arc::new(crate::teradata::TeradataDriver::new(crate::teradata::TeradataConfig::from_env_source(config, env)?)?)),
            #[cfg(feature = "sybase")]
            "sybase" | "sybaseiq" => {
                let flavor = if db_type == "sybase" { crate::sybase::Flavor::Ase } else { crate::sybase::Flavor::Iq };
                Ok(Arc::new(crate::sybase::SybaseDriver::new(crate::sybase::SybaseConfig::from_env_source(config, env, flavor)?)?))
            }
            #[cfg(feature = "hana")]
            "hana" => Ok(Arc::new(crate::hana::HanaDriver::new(crate::hana::HanaConfig::from_env_source(config, env)?)?)),
            #[cfg(feature = "erp")]
            "sap_s4hana" | "sap_extractors" => {
                let kind = if db_type == "sap_s4hana" { crate::files::odata::Kind::S4Hana } else { crate::files::odata::Kind::Extractors };
                let remote = crate::files::odata::ODataRemote::new(crate::files::odata::ODataConfig::from_env_source(&config, env, kind)?);
                let schema = if db_type == "sap_s4hana" { "sap_s4hana" } else { "sap_extractors" };
                files_driver(config, remote, schema, db_type, env)
            }
            #[cfg(feature = "erp")]
            "oracle_erp" => {
                let remote = crate::files::oracle_erp::OracleErpRemote::new(crate::files::oracle_erp::OracleErpConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "oracle_erp", db_type, env)
            }
            #[cfg(feature = "erp")]
            "netsuite" => {
                let remote = crate::files::netsuite::NetSuiteRemote::new(crate::files::netsuite::NetSuiteConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "netsuite", db_type, env)
            }
            #[cfg(feature = "erp")]
            "salesforce" => {
                let remote = crate::files::salesforce::SalesforceRemote::new(crate::files::salesforce::SalesforceConfig::from_env_source(&config, env)?);
                files_driver(config, remote, "salesforce", db_type, env)
            }
            #[cfg(feature = "rest")]
            t if REST_DB_TYPES.contains(&t) => {
                let remote = crate::files::rest::RestRemote::new(crate::files::rest::RestConfig::from_env_source(t, &config, env)?);
                let schema: &'static str = remote.config.connector.id.as_str();
                files_driver(config, remote, schema, t, env)
            }
            #[cfg(feature = "huggingface")]
            "huggingface" => {
                let remote = crate::files::huggingface::HfRemote::new(crate::files::huggingface::HfConfig::from_env_source(&config, env)?);
                // Each config and split is a folder of shards: one table.
                files_driver(config, remote, "huggingface", "huggingfacefolders", env)
            }
            #[cfg(feature = "azurestorage")]
            "azurestorage" => Ok(Arc::new(crate::azure_storage::AzureStorageDriver::new(
                crate::azure_storage::AzureStorageConfig::from_env_source(config, env)?,
            )?)),
            #[cfg(feature = "ga4")]
            "ga4" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::Ga4Source::new(crate::api::Ga4Config::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "youtube")]
            "youtube" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::YoutubeSource::new(crate::api::YoutubeConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "piwebapi")]
            "piwebapi" => Ok(Arc::new(crate::api::ApiDriver::new(crate::api::PiSource::new(
                crate::api::PiConfig::from_env_source(config, env)?,
            ))?)),
            #[cfg(feature = "searchconsole")]
            "searchconsole" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::SearchConsoleSource::new(
                    crate::api::SearchConsoleConfig::from_env_source(config, env)?,
                ),
            )?)),
            #[cfg(feature = "meta")]
            "meta" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::MetaSource::new(crate::api::MetaConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "metaads")]
            "metaads" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::MetaAdsSource::new(crate::api::MetaAdsConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "googleads")]
            "googleads" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::GoogleAdsSource::new(crate::api::GoogleAdsConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "linkedin")]
            "linkedin" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::LinkedInSource::new(crate::api::LinkedInConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "criteo")]
            "criteo" => Ok(Arc::new(crate::api::ApiDriver::new(crate::api::CriteoSource::new(
                crate::api::CriteoConfig::from_env_source(config, env)?,
            ))?)),
            #[cfg(feature = "tiktok")]
            "tiktok" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::TikTokSource::new(crate::api::TikTokConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "gbp")]
            "gbp" => Ok(Arc::new(crate::api::ApiDriver::new(crate::api::GbpSource::new(
                crate::api::GbpConfig::from_env_source(config, env)?,
            ))?)),
            #[cfg(feature = "threads")]
            "threads" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::ThreadsSource::new(crate::api::ThreadsConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "whatsapp")]
            "whatsapp" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::WhatsAppSource::new(crate::api::WhatsAppConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "pinterest")]
            "pinterest" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::PinterestSource::new(crate::api::PinterestConfig::from_env_source(
                    config, env,
                )?),
            )?)),
            #[cfg(feature = "microsoftads")]
            "microsoftads" => Ok(Arc::new(crate::api::ApiDriver::new(
                crate::api::MicrosoftAdsSource::new(
                    crate::api::MicrosoftAdsConfig::from_env_source(config, env)?,
                ),
            )?)),
            // It needs the child drivers of its sources; the server builds it.
            #[cfg(feature = "federation")]
            "federated" => Err(DriverError::Config(FEDERATED_NEEDS_SOURCES.to_string())),
            "jdbc" => Err(DriverError::DroppedDriver {
                db_type: "jdbc".to_string(),
                reason: JDBC_DROPPED_REASON.to_string(),
            }),
            other if Self::is_known(other) => {
                Err(DriverError::UnsupportedDriver(other.to_string()))
            }
            other => Err(DriverError::UnknownDriver(other.to_string())),
        }
    }

    /// Reads `CUBEJS_DB_TYPE` (and the rest of the configuration) for
    /// `data_source` from the environment and instantiates the driver.
    pub fn create_from_env(data_source: Option<&str>) -> Result<Arc<dyn Driver>> {
        let config = DriverConfig::from_env(data_source)?;
        let db_type = config.data_source.db_type.clone().ok_or_else(|| {
            DriverError::Config(format!(
                "CUBEJS_DB_TYPE is not set for the {} data source",
                config.data_source.data_source
            ))
        })?;
        Self::create(&db_type, config)
    }
}

/// A [`crate::files::FilesDriver`] over `remote`: each folder a table when
/// `db_type` ends in `folders`, each file else; the tables in `schema`.
#[cfg(feature = "files")]
fn files_driver(
    config: DriverConfig,
    remote: impl crate::files::Remote,
    schema: &'static str,
    db_type: &str,
    env: &dyn EnvSource,
) -> Result<Arc<dyn Driver>> {
    let layout = if db_type.ends_with("folders") {
        crate::files::Layout::Folders
    } else {
        crate::files::Layout::Files
    };
    let options = crate::files::FilesOptions::from_env(schema, layout, env)?;
    Ok(Arc::new(crate::files::FilesDriver::new(config, Arc::new(remote), options)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unported_types_are_reported_clearly() {
        for t in KNOWN_DB_TYPES
            .iter()
            .filter(|t| !IMPLEMENTED_DB_TYPES.contains(t) && **t != "jdbc")
        {
            let err = DriverFactory::create(t, DriverConfig::default())
                .err()
                .expect("must fail");
            assert_eq!(
                err.to_string(),
                format!("Database driver is not implemented in Rust yet: {t}")
            );
        }
    }

    #[test]
    fn jdbc_is_dropped_with_a_pointer_to_native_drivers() {
        let err = DriverFactory::create("jdbc", DriverConfig::default())
            .err()
            .expect("must fail");
        let message = err.to_string();
        assert!(message.starts_with(
            "Database driver jdbc is not available in the Rust server: the generic JDBC driver needs a Java runtime."
        ));
        assert!(message.contains("CUBEJS_DB_TYPE=mysql, athena or hive"));
    }

    #[test]
    fn unknown_type() {
        let err = DriverFactory::create("nosuchdb", DriverConfig::default())
            .err()
            .expect("must fail");
        assert_eq!(err.to_string(), "Unknown database type: nosuchdb");
    }

    /// Minimal configuration a driver needs to be *constructed*.
    fn config_for(db_type: &str) -> DriverConfig {
        let mut config = DriverConfig::default();
        // `DruidDriver` refuses to start without an endpoint, like the Node
        // driver ("Please specify CUBEJS_DB_URL").
        if db_type == "druid" {
            config.data_source.url = Some("http://localhost:8888".to_string());
        }
        // MinIO needs its endpoint (or a host) to point the S3 client at.
        if db_type == "minio" || db_type == "ozone" || db_type == "ceph" {
            config.data_source.host = Some("localhost".to_string());
        }
        // An Azure account needs its name and a key (base64).
        if db_type == "azurestorage" {
            config.data_source.user = Some("account".to_string());
            config.data_source.password = Some("a2V5".to_string());
        }
        // Oracle builds its connect string from host and service name.
        if db_type == "oracle" {
            config.data_source.host = Some("localhost".to_string());
            config.data_source.database = Some("FREEPDB1".to_string());
        }
        // SQLite needs a file name (`CUBEJS_DB_NAME`); `:memory:` opens none.
        if db_type == "sqlite" {
            config.data_source.database = Some(":memory:".to_string());
        }
        // Pinot has no default broker port.
        if db_type == "pinot" {
            config.data_source.port = Some(8099);
        }
        config.data_source.db_type = Some(db_type.to_string());
        config
    }

    /// Types whose constructor reads mandatory variables from the
    /// environment, as the Node.js drivers do; created without them, they
    /// fail with a configuration error naming the variable.
    const NEEDS_ENV: &[(&str, &str)] = &[
        ("databricks-jdbc", "CUBEJS_DB_DATABRICKS_URL"),
        ("mysqlauroraserverless", "secretArn"),
        ("ga4", "CUBEJS_DB_GA4_PROPERTY_ID"),
        ("youtube", "CUBEJS_DB_YOUTUBE_API_KEY"),
        ("searchconsole", "CUBEJS_DB_SEARCHCONSOLE_SITE_URL"),
        ("piwebapi", "CUBEJS_DB_PI_URL"),
        ("meta", "CUBEJS_DB_META_ACCESS_TOKEN"),
        ("metaads", "CUBEJS_DB_METAADS_ACCESS_TOKEN"),
        ("googleads", "CUBEJS_DB_GOOGLEADS_DEVELOPER_TOKEN"),
        ("linkedin", "CUBEJS_DB_LINKEDIN_ACCESS_TOKEN"),
        ("tiktok", "CUBEJS_DB_TIKTOK_ADVERTISER_IDS"),
        ("criteo", "CUBEJS_DB_CRITEO_CLIENT_ID"),
        ("excel", "CUBEJS_DB_EXCEL_PATH"),
        ("ftp", "CUBEJS_DB_HOST"),
        ("ftpfolders", "CUBEJS_DB_HOST"),
        ("sftp", "CUBEJS_DB_HOST"),
        ("sftpfolders", "CUBEJS_DB_HOST"),
        ("gdrive", "CUBEJS_DB_GDRIVE_CREDENTIALS"),
        ("gdrivefolders", "CUBEJS_DB_GDRIVE_CREDENTIALS"),
        ("gsheets", "CUBEJS_DB_GSHEETS_CREDENTIALS"),
        ("onedrive", "CUBEJS_DB_MS_TENANT_ID"),
        ("onedrivefolders", "CUBEJS_DB_MS_TENANT_ID"),
        ("sharepoint", "CUBEJS_DB_MS_TENANT_ID"),
        ("sharepointfolders", "CUBEJS_DB_MS_TENANT_ID"),
        ("kaggle", "CUBEJS_DB_KAGGLE_USERNAME"),
        ("gem", "CUBEJS_DB_GEM_EMAIL"),
        ("huggingface", "CUBEJS_DB_HF_DATASETS"),
        ("hana", "CUBEJS_DB_HOST"),
        ("sybase", "CUBEJS_DB_HOST"),
        ("sybaseiq", "CUBEJS_DB_HOST"),
        ("teradata", "CUBEJS_DB_HOST"),
        ("sap_s4hana", "CUBEJS_DB_SAP_URL"),
        ("sap_extractors", "CUBEJS_DB_SAP_URL"),
        ("oracle_erp", "CUBEJS_DB_ORACLE_ERP_URL"),
        ("netsuite", "CUBEJS_DB_NETSUITE_ACCOUNT"),
        ("salesforce", "CUBEJS_DB_SALESFORCE_URL"),
        ("gbp", "CUBEJS_DB_GBP_CLIENT_ID"),
        ("threads", "CUBEJS_DB_THREADS_ACCESS_TOKEN"),
        ("whatsapp", "CUBEJS_DB_WHATSAPP_ACCESS_TOKEN"),
        ("pinterest", "CUBEJS_DB_PINTEREST_ACCESS_TOKEN"),
        ("microsoftads", "CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN"),
    ];

    #[test]
    fn types_with_mandatory_variables_name_them() {
        for (db_type, variable) in NEEDS_ENV {
            if !DriverFactory::is_implemented(db_type) {
                continue;
            }
            // Only meaningful when the variable is not set in this process.
            if std::env::var(variable).is_ok() {
                continue;
            }
            let err = DriverFactory::create(db_type, config_for(db_type))
                .err()
                .unwrap_or_else(|| panic!("{db_type} must fail without {variable}"));
            assert!(err.to_string().contains(variable), "{db_type}: {err}");
        }
    }

    #[tokio::test]
    async fn every_implemented_type_is_created_without_connecting() {
        for db_type in IMPLEMENTED_DB_TYPES {
            if NEEDS_ENV.iter().any(|(t, _)| t == db_type) {
                continue;
            }
            // Built by the server from its sources' drivers
            // (`FederatedDriver::new`), never by the factory.
            if *db_type == "federated" {
                let err = DriverFactory::create(db_type, config_for(db_type))
                    .err()
                    .expect("federated is not built by the factory");
                assert_eq!(err.to_string(), FEDERATED_NEEDS_SOURCES);
                continue;
            }
            let driver = DriverFactory::create(db_type, config_for(db_type))
                .unwrap_or_else(|e| panic!("{db_type}: {e}"));
            driver.release().await.unwrap();
        }
    }

    #[test]
    fn druid_requires_an_endpoint() {
        let err = DriverFactory::create("druid", DriverConfig::default())
            .err()
            .expect("must fail");
        assert_eq!(err.to_string(), "Please specify CUBEJS_DB_URL");
    }

    #[tokio::test]
    async fn the_new_drivers_keep_their_dialects() {
        let mssql = DriverFactory::create("mssql", DriverConfig::default()).unwrap();
        assert_eq!(mssql.param(0), "@_1");
        assert_eq!(
            mssql.wrap_query_with_limit("SELECT 1", 5),
            "SELECT TOP 5 * FROM (SELECT 1) AS t"
        );

        let redshift = DriverFactory::create("redshift", DriverConfig::default()).unwrap();
        assert_eq!(redshift.param(0), "$1");
        assert!(!redshift.read_only());
        assert!(redshift.primary_keys_query(None).is_none());

        let bigquery = DriverFactory::create("bigquery", DriverConfig::default()).unwrap();
        assert_eq!(bigquery.quote_identifier("Orders"), "`Orders`");

        let snowflake = DriverFactory::create("snowflake", DriverConfig::default()).unwrap();
        assert!(snowflake.capabilities().unload_without_temp_table);

        let firebolt = DriverFactory::create("firebolt", DriverConfig::default()).unwrap();
        assert!(firebolt.read_only());

        let druid = DriverFactory::create("druid", config_for("druid")).unwrap();
        assert!(druid.read_only());

        for d in [mssql, redshift, bigquery, snowflake, firebolt, druid] {
            d.release().await.unwrap();
        }
    }

    #[tokio::test]
    async fn driver_dialects_differ_per_type() {
        let mysql = DriverFactory::create("mysql", DriverConfig::default()).unwrap();
        assert_eq!(mysql.quote_identifier("a"), "`a`");
        assert_eq!(mysql.param(0), "?");
        assert!(mysql.capabilities().incremental_schema_loading);

        let clickhouse = DriverFactory::create("clickhouse", DriverConfig::default()).unwrap();
        assert_eq!(clickhouse.quote_identifier("a"), "\"a\"");
        assert!(clickhouse.capabilities().unload_without_temp_table);

        let cubestore = DriverFactory::create("cubestore", DriverConfig::default()).unwrap();
        assert_eq!(cubestore.quote_identifier("a"), "`a`");
        assert!(cubestore.capabilities().csv_import);
        assert!(cubestore.capabilities().stream_import);
        assert!(!cubestore.read_only());

        for d in [mysql, clickhouse, cubestore] {
            d.release().await.unwrap();
        }
    }

    #[tokio::test]
    async fn postgres_is_created_without_connecting() {
        let driver = DriverFactory::create("postgres", DriverConfig::default()).unwrap();
        assert_eq!(driver.param(0), "$1");
        assert!(driver.capabilities().incremental_schema_loading);
        driver.release().await.unwrap();
    }
}
