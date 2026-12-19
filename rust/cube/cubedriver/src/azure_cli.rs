//! Azure credentials from the Azure CLI login of the machine the server runs
//! on (`az login`): no secret is configured or stored.
//!
//! * [`storage_token`]: an Azure AD token for Azure Storage
//!   (`az account get-access-token --resource https://storage.azure.com/`),
//!   for listing and reading blobs here;
//! * [`container_sas`]: a user delegation SAS of one container, read and list
//!   only, for an engine that reads the files itself (ClickHouse's
//!   `azureBlobStorage`), signed with the login's own key
//!   (`az storage container generate-sas --as-user --auth-mode login`).
//!
//! Both are kept in memory until shortly before they expire. The login's
//! roles on the account decide what can be read.

use std::collections::HashMap;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::error::{DriverError, Result};

const STORAGE_RESOURCE: &str = "https://storage.azure.com/";
/// How long a SAS made here lives.
const SAS_LIFETIME: Duration = Duration::from_secs(2 * 3600);
/// Renewed this long before it expires.
const MARGIN: Duration = Duration::from_secs(15 * 60);
/// The longest an `az` call may take.
const AZ_TIMEOUT: Duration = Duration::from_secs(60);

static CACHE: Mutex<Option<HashMap<String, (String, Instant)>>> = Mutex::new(None);

fn cached(key: &str) -> Option<String> {
    let cache = CACHE.lock().unwrap();
    let (value, until) = cache.as_ref()?.get(key)?;
    (Instant::now() < *until).then(|| value.clone())
}

fn keep(key: &str, value: &str, valid_for: Duration) {
    let until = Instant::now() + valid_for.saturating_sub(MARGIN);
    CACHE
        .lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(key.to_string(), (value.to_string(), until));
}

fn failed(message: String) -> DriverError {
    DriverError::Connection {
        pool_name: "azurestorage".to_string(),
        message,
    }
}

/// Runs `az` with `args`; its output, trimmed. What it prints on failure
/// says why (not logged in, no role…); it holds no secret.
async fn az(args: Vec<String>) -> Result<String> {
    let what = args.iter().take(3).cloned().collect::<Vec<_>>().join(" ");
    let run = tokio::task::spawn_blocking(move || Command::new("az").args(&args).output());
    let output = tokio::time::timeout(AZ_TIMEOUT, run)
        .await
        .map_err(|_| failed(format!("az {what}: no answer in {}s", AZ_TIMEOUT.as_secs())))?
        .map_err(|e| failed(format!("az {what}: {e}")))?
        .map_err(|e| failed(format!("The Azure CLI (az) cannot run on the server: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let reason = stderr
            .lines()
            .find(|l| l.contains("ERROR"))
            .unwrap_or_else(|| stderr.lines().next().unwrap_or(""))
            .trim();
        return Err(failed(format!(
            "az {what} failed (is the server's `az login` valid, with a role on the account?): {reason}"
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// An Azure AD access token for Azure Storage.
pub async fn storage_token() -> Result<String> {
    if let Some(token) = cached("token") {
        return Ok(token);
    }
    let out = az(vec![
        "account".into(),
        "get-access-token".into(),
        "--resource".into(),
        STORAGE_RESOURCE.into(),
        "--query".into(),
        "[accessToken, expires_on]".into(),
        "-o".into(),
        "tsv".into(),
    ])
    .await?;
    let mut lines = out.lines();
    let token = lines
        .next()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| failed("az account get-access-token gave no token".to_string()))?
        .to_string();
    let expires = lines
        .next()
        .and_then(|e| e.trim().parse::<i64>().ok())
        .map(|at| at - chrono::Utc::now().timestamp())
        .filter(|left| *left > 0)
        .map(|left| Duration::from_secs(left as u64))
        // An older CLI prints no epoch: a token lives about an hour.
        .unwrap_or(Duration::from_secs(45 * 60));
    keep("token", &token, expires);
    Ok(token)
}

/// A user delegation SAS (without `?`) of `container`, read and list only.
pub async fn container_sas(account: &str, container: &str) -> Result<String> {
    let key = format!("sas:{account}/{container}");
    if let Some(sas) = cached(&key) {
        return Ok(sas);
    }
    let expiry = (chrono::Utc::now() + chrono::Duration::from_std(SAS_LIFETIME).unwrap())
        .format("%Y-%m-%dT%H:%MZ")
        .to_string();
    let sas = az(vec![
        "storage".into(),
        "container".into(),
        "generate-sas".into(),
        "--account-name".into(),
        account.into(),
        "--name".into(),
        container.into(),
        "--permissions".into(),
        "rl".into(),
        "--expiry".into(),
        expiry,
        "--https-only".into(),
        "--auth-mode".into(),
        "login".into(),
        "--as-user".into(),
        "-o".into(),
        "tsv".into(),
    ])
    .await?;
    let sas = sas.trim_matches('"').trim_start_matches('?').to_string();
    if !sas.contains("sig=") {
        return Err(failed(format!(
            "az storage container generate-sas gave no SAS for {container}"
        )));
    }
    keep(&key, &sas, SAS_LIFETIME);
    Ok(sas)
}
