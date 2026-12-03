//! `microsoftads` against an in-process fake of the Microsoft Advertising
//! API v13 (REST: Campaign Management `Campaigns/QueryByAccountId`,
//! Reporting `GenerateReport/Submit` and `/Poll`, the zipped report
//! download) and of the Microsoft identity platform's token endpoint.
//! Nothing here calls Microsoft.

use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value};

use super::*;
use crate::api::ApiDriver;
use crate::aws_test_server::{MockRequest, MockResponse, MockServer};
use crate::driver::Driver;
use crate::types::QueryOptions;

const CLIENT_ID: &str = "8f1c2e4a-0000-4b5c-9d6e-a1b2c3d4e5f6";
const CLIENT_SECRET: &str = "msa-client-secret-0123456789";
const DEV_TOKEN: &str = "msa-developer-token-0123456789";
/// The configured refresh token.
const REFRESH: &str = "M.C1_configured-refresh-secret";
/// Access tokens the fake issues: `<prefix><n>`.
const ISSUED_AT: &str = "EwB-issued-access-secret-";
/// Refresh tokens the fake rotates to: `<prefix><n>`.
const ISSUED_RT: &str = "M.C1_rotated-refresh-secret-";
const CUSTOMER: &str = "251000001";
const ACCOUNTS: [&str; 3] = ["150000001", "150000002", "150000003"];
/// A Unix time of the tests' clock.
const T0: u64 = 1_780_000_000;
/// The access tokens' lifetime the fake gives (an hour).
const EXPIRES_IN: u64 = 3600;
/// When a token issued at `t` is renewed: five minutes before it expires.
const RENEW_AFTER: u64 = EXPIRES_IN - 300;
/// The download link's signature (a secret of the link, never shown).
const SIGNATURE: &str = "sig=download-signature-secret";

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
}

fn day(back: i64) -> NaiveDate {
    today() - chrono::Duration::days(back)
}

fn ymd(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

static SCRATCH: AtomicUsize = AtomicUsize::new(0);

fn scratch_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cube-microsoftads-test-{}-{}",
        std::process::id(),
        SCRATCH.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn env_for(endpoint: &str, cache: &Path) -> HashMap<String, String> {
    [
        ("CUBEJS_DB_TYPE", "microsoftads".to_string()),
        ("CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN", DEV_TOKEN.to_string()),
        ("CUBEJS_DB_MICROSOFTADS_CLIENT_ID", CLIENT_ID.to_string()),
        ("CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET", CLIENT_SECRET.to_string()),
        ("CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN", REFRESH.to_string()),
        ("CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID", CUSTOMER.to_string()),
        ("CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS", ACCOUNTS.join(",")),
        ("CUBEJS_DB_MICROSOFTADS_API_URL", endpoint.to_string()),
        ("CUBEJS_DB_MICROSOFTADS_TOKEN_URL", format!("{endpoint}/token")),
        ("CUBEJS_API_CACHE_DIR", cache.display().to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}

fn config(env: &HashMap<String, String>) -> Result<MicrosoftAdsConfig> {
    let driver = DriverConfig::from_env_source(env, None, false)?;
    MicrosoftAdsConfig::from_env_source(driver, env)
}

/// A driver of `env` whose clock says `now` and today is [`today`], polling
/// every few milliseconds, `change` applied to its settings.
fn driver_with(
    env: &HashMap<String, String>,
    now: u64,
    change: impl FnOnce(&mut MicrosoftAdsConfig),
) -> ApiDriver<MicrosoftAdsSource> {
    let mut config = config(env).unwrap();
    config.poll_first = std::time::Duration::from_millis(1);
    config.poll_most = std::time::Duration::from_millis(4);
    change(&mut config);
    let source = MicrosoftAdsSource::new(config);
    source.set_today(Some(today()));
    source.set_now(Some(now));
    ApiDriver::idle(source).unwrap()
}

fn driver_at(env: &HashMap<String, String>, now: u64) -> ApiDriver<MicrosoftAdsSource> {
    driver_with(env, now, |_| {})
}

fn driver_for(endpoint: &str, cache: &Path) -> ApiDriver<MicrosoftAdsSource> {
    driver_at(&env_for(endpoint, cache), T0)
}

/// One call the fake received.
#[derive(Debug, Clone)]
struct Call {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    /// The JSON body of an API call.
    body: Value,
    /// The form of a token request.
    form: HashMap<String, String>,
}

impl Call {
    fn bearer(&self) -> Option<String> {
        self.headers
            .get("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::to_string)
    }
}

fn fault(status: u16, code: i64, error_code: &str, message: &str) -> MockResponse {
    MockResponse::json(
        status,
        "application/json",
        json!({"TrackingId": "a1b2", "Type": "AdApiFaultDetail",
            "Errors": [{"Code": code, "Detail": null, "ErrorCode": error_code, "Message": message}]}),
    )
}

fn ok(body: Value) -> MockResponse {
    MockResponse::json(200, "application/json", body)
}

/// The campaigns of each account, with their type (the third account has
/// none). `7100013` never delivers: it has no report rows.
fn campaigns_of(account: &str) -> Vec<(&'static str, &'static str)> {
    match account {
        a if a == ACCOUNTS[0] => vec![
            ("7100011", "Search"),
            ("7100012", "Shopping"),
            ("7100013", "PerformanceMax"),
        ],
        a if a == ACCOUNTS[1] => vec![("7100021", "Search")],
        _ => vec![],
    }
}

fn campaign_name(id: &str) -> String {
    match id {
        // A name the CSV has to quote.
        "7100012" => "Shoes, \"Sale\"".to_string(),
        _ => format!("Campaign {id}"),
    }
}

/// (campaign, ad group, keyword id, keyword) of each account.
fn keywords_of(account: &str) -> Vec<(&'static str, &'static str, &'static str, &'static str)> {
    match account {
        a if a == ACCOUNTS[0] => vec![
            ("7100011", "8100011", "9100011", "red shoes"),
            ("7100011", "8100011", "9100012", "shoes, \"cheap\""),
        ],
        a if a == ACCOUNTS[1] => vec![("7100021", "8100021", "9100021", "blue hats")],
        _ => vec![],
    }
}

fn currency_of(account: &str) -> &'static str {
    match account {
        a if a == ACCOUNTS[0] => "USD",
        _ => "EUR",
    }
}

/// A report the fake was asked for.
#[derive(Debug, Clone)]
struct Report {
    kind: String,
    account: String,
    columns: Vec<String>,
    start: NaiveDate,
    end: NaiveDate,
    polls: usize,
}

/// The fake Microsoft Advertising API and token endpoint.
struct Fake {
    endpoint: Mutex<String>,
    /// Access tokens API calls accept.
    valid: Mutex<HashSet<String>>,
    /// Refresh tokens the token endpoint accepts.
    refreshable: Mutex<HashSet<String>>,
    /// Whether a renewal rotates the refresh token.
    rotate: AtomicBool,
    issued: AtomicUsize,
    expires_in: AtomicU64,
    /// Called when a refresh token is refused, before the answer (another
    /// process of the same connection that renewed at the same time).
    on_refused: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
    /// An account whose calls fail with 500.
    failing: Mutex<Option<String>>,
    /// Polls answered Pending before Success.
    pending_polls: AtomicUsize,
    /// Every poll answers Pending.
    never_ready: AtomicBool,
    /// Every poll answers Error.
    report_error: AtomicBool,
    /// The token endpoint answers this status (an outage), when set.
    token_down: Mutex<Option<u16>>,
    phase: AtomicI64,
    reports: Mutex<Vec<Report>>,
    calls: Mutex<Vec<Call>>,
}

impl Fake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            endpoint: Mutex::new(String::new()),
            valid: Mutex::new(HashSet::new()),
            refreshable: Mutex::new([REFRESH.to_string()].into_iter().collect()),
            rotate: AtomicBool::new(true),
            issued: AtomicUsize::new(0),
            expires_in: AtomicU64::new(EXPIRES_IN),
            on_refused: Mutex::new(None),
            failing: Mutex::new(None),
            pending_polls: AtomicUsize::new(2),
            never_ready: AtomicBool::new(false),
            report_error: AtomicBool::new(false),
            token_down: Mutex::new(None),
            phase: AtomicI64::new(0),
            reports: Mutex::new(Vec::new()),
            calls: Mutex::new(Vec::new()),
        })
    }

    fn calls(&self) -> Vec<Call> {
        self.calls.lock().unwrap().clone()
    }

    fn clear(&self) {
        self.calls.lock().unwrap().clear();
    }

    fn calls_to(&self, suffix: &str) -> Vec<Call> {
        self.calls()
            .into_iter()
            .filter(|c| c.path.ends_with(suffix))
            .collect()
    }

    /// The refresh tokens sent to the token endpoint, in order.
    fn refreshes(&self) -> Vec<String> {
        self.calls_to("/token")
            .iter()
            .map(|c| c.form.get("refresh_token").cloned().unwrap_or_default())
            .collect()
    }

    /// The Bearer tokens of the API calls, in order, without repeats.
    fn bearers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for c in self.calls() {
            if let Some(b) = c.bearer() {
                if out.last() != Some(&b) {
                    out.push(b);
                }
            }
        }
        out
    }

    fn impressions(&self, id: &str, d: NaiveDate) -> i64 {
        id[4..].parse::<i64>().unwrap() * 100 + d.day() as i64 + 1000 * self.phase.load(Ordering::SeqCst)
    }

    fn token(&self, request: &MockRequest) -> MockResponse {
        if let Some(status) = *self.token_down.lock().unwrap() {
            return MockResponse::json(
                status,
                "application/json",
                json!({"error": "temporarily_unavailable",
                    "error_description": "AADSTS90033: A transient error has occurred. Please try again."}),
            );
        }
        let form: HashMap<String, String> = url::form_urlencoded::parse(&request.body)
            .into_owned()
            .collect();
        let oauth = |error: &str, description: &str| {
            MockResponse::json(
                400,
                "application/json",
                json!({"error": error, "error_description": description, "error_codes": [70000]}),
            )
        };
        if form.get("client_id").map(String::as_str) != Some(CLIENT_ID) {
            return oauth("unauthorized_client", "AADSTS700016: Application not found.");
        }
        if form.get("client_secret").map(String::as_str) != Some(CLIENT_SECRET) {
            return oauth("invalid_client", "AADSTS7000215: Invalid client secret provided.");
        }
        if form.get("grant_type").map(String::as_str) != Some("refresh_token") {
            return oauth("unsupported_grant_type", "AADSTS70003: unsupported grant type");
        }
        let scope = form.get("scope").cloned().unwrap_or_default();
        let scopes: Vec<&str> = scope.split(' ').collect();
        if !scopes.contains(&"https://ads.microsoft.com/msads.manage")
            || !scopes.contains(&"offline_access")
        {
            return oauth("invalid_scope", "AADSTS70011: invalid scope");
        }
        let sent = form.get("refresh_token").cloned().unwrap_or_default();
        if !self.refreshable.lock().unwrap().contains(&sent) {
            if let Some(hook) = self.on_refused.lock().unwrap().take() {
                hook();
            }
            // The message may echo what it was sent.
            return oauth(
                "invalid_grant",
                &format!(
                    "AADSTS70000: The provided grant has expired ({sent}).\r\nTrace ID: 1\r\nCorrelation ID: 2"
                ),
            );
        }
        let n = self.issued.fetch_add(1, Ordering::SeqCst) + 1;
        let access = format!("{ISSUED_AT}{n}");
        self.valid.lock().unwrap().insert(access.clone());
        let mut answer = json!({
            "token_type": "Bearer",
            "scope": "https://ads.microsoft.com/msads.manage",
            "expires_in": self.expires_in.load(Ordering::SeqCst),
            "ext_expires_in": 3600,
            "access_token": access,
        });
        if self.rotate.load(Ordering::SeqCst) {
            let rotated = format!("{ISSUED_RT}{n}");
            let mut refreshable = self.refreshable.lock().unwrap();
            refreshable.remove(&sent);
            refreshable.insert(rotated.clone());
            answer["refresh_token"] = json!(rotated);
        }
        ok(answer)
    }

    fn answer(&self, request: &MockRequest) -> MockResponse {
        let path = request
            .target
            .split_once('?')
            .map_or(request.target.as_str(), |(p, _)| p)
            .to_string();
        let headers: HashMap<String, String> = request
            .headers
            .iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
            .collect();
        let body = request.json();
        let form = if path == "/token" {
            url::form_urlencoded::parse(&request.body).into_owned().collect()
        } else {
            HashMap::new()
        };
        self.calls.lock().unwrap().push(Call {
            method: request.method.clone(),
            path: path.clone(),
            headers: headers.clone(),
            body: body.clone(),
            form,
        });
        if path == "/token" {
            if request.method != "POST" {
                return MockResponse::json(405, "application/json", json!({"error": "POST"}));
            }
            return self.token(request);
        }
        if let Some(id) = path.strip_prefix("/download/") {
            return self.download(id, &request.target);
        }
        if request.method != "POST" {
            return fault(405, 0, "InternalError", "POST only");
        }
        // The API calls: Bearer, developer token, customer, account.
        let Some(bearer) = headers
            .get("authorization")
            .and_then(|v| v.strip_prefix("Bearer "))
        else {
            return fault(401, 105, "InvalidCredentials", "Authentication failed.");
        };
        if !self.valid.lock().unwrap().contains(bearer) {
            return fault(
                401,
                109,
                "AuthenticationTokenExpired",
                "Authentication token expired. Please renew it or obtain a new token.",
            );
        }
        if headers.get("developertoken").map(String::as_str) != Some(DEV_TOKEN) {
            return fault(401, 105, "InvalidCredentials", "Authentication failed.");
        }
        if headers.get("customerid").map(String::as_str) != Some(CUSTOMER) {
            return fault(400, 1029, "CampaignServiceCustomerIdHasToBeSpecified", "CustomerId");
        }
        let Some(account) = headers.get("customeraccountid").cloned() else {
            return fault(400, 1102, "CampaignServiceInvalidAccountId", "no account");
        };
        if self.failing.lock().unwrap().as_deref() == Some(account.as_str()) {
            return fault(500, 0, "InternalError", "An internal error has occurred.");
        }
        match path.as_str() {
            "/CampaignManagement/v13/Campaigns/QueryByAccountId" => {
                if body["AccountId"].as_str() != Some(account.as_str()) {
                    return fault(400, 1102, "CampaignServiceInvalidAccountId", "AccountId");
                }
                if !ACCOUNTS.contains(&account.as_str()) {
                    return fault(
                        400,
                        1102,
                        "CampaignServiceInvalidAccountId",
                        "The account identifier is not valid.",
                    );
                }
                let kind = body["CampaignType"].as_str().unwrap_or("Search");
                let campaigns: Vec<Value> = campaigns_of(&account)
                    .into_iter()
                    .filter(|(_, t)| *t == kind)
                    .map(|(id, t)| {
                        json!({
                            "Id": id,
                            "Name": campaign_name(id),
                            "Status": "Active",
                            "CampaignType": t,
                            "BudgetType": "DailyBudgetStandard",
                            "DailyBudget": 25.5,
                            "TimeZone": "BrasiliaTimeZone",
                            "Languages": ["All"],
                        })
                    })
                    .collect();
                ok(json!({"Campaigns": campaigns}))
            }
            "/Reporting/v13/GenerateReport/Submit" => self.submit(&account, &body),
            "/Reporting/v13/GenerateReport/Poll" => self.poll(&body),
            _ => fault(404, 0, "InternalError", "Not found"),
        }
    }

    fn submit(&self, account: &str, body: &Value) -> MockResponse {
        let r = &body["ReportRequest"];
        let kind = r["Type"].as_str().unwrap_or_default().to_string();
        if !["CampaignPerformanceReportRequest", "KeywordPerformanceReportRequest"]
            .contains(&kind.as_str())
        {
            return fault(400, 2001, "ReportingServiceInvalidReportType", "type");
        }
        if r["Aggregation"] != "Daily" || r["Format"] != "Csv" {
            return fault(400, 2002, "ReportingServiceInvalidReportAggregation", "Daily Csv");
        }
        let ids: Vec<String> = r["Scope"]["AccountIds"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
            .collect();
        if ids != [account.to_string()] {
            return fault(400, 2003, "ReportingServiceInvalidAccountIds", "scope");
        }
        if !ACCOUNTS.contains(&account) {
            return fault(400, 106, "UserIsNotAuthorized", "The user is not authorized.");
        }
        let date = |d: &Value| {
            NaiveDate::from_ymd_opt(
                d["Year"].as_i64().unwrap_or(0) as i32,
                d["Month"].as_u64().unwrap_or(0) as u32,
                d["Day"].as_u64().unwrap_or(0) as u32,
            )
        };
        let (Some(start), Some(end)) = (
            date(&r["Time"]["CustomDateRangeStart"]),
            date(&r["Time"]["CustomDateRangeEnd"]),
        ) else {
            return fault(400, 2004, "ReportingServiceInvalidCustomDateRange", "dates");
        };
        // Daily data is kept 36 months.
        if start < today() - chrono::Duration::days(1095) || end < start || end > today() {
            return fault(400, 2005, "ReportingServiceInvalidCustomDateRangeStart", "range");
        }
        let columns: Vec<String> = r["Columns"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str().map(str::to_string))
            .collect();
        if !columns.iter().any(|c| c == "TimePeriod") {
            return fault(400, 2006, "ReportingServiceRequiredColumnsNotSelected", "TimePeriod");
        }
        let mut reports = self.reports.lock().unwrap();
        reports.push(Report {
            kind,
            account: account.to_string(),
            columns,
            start,
            end,
            polls: 0,
        });
        ok(json!({"ReportRequestId": format!("r{}", reports.len() - 1)}))
    }

    fn poll(&self, body: &Value) -> MockResponse {
        let id = body["ReportRequestId"].as_str().unwrap_or_default();
        let Some(i) = id.strip_prefix('r').and_then(|i| i.parse::<usize>().ok()) else {
            return fault(400, 2100, "ReportingServiceInvalidReportId", "id");
        };
        let mut reports = self.reports.lock().unwrap();
        let Some(report) = reports.get_mut(i) else {
            return fault(400, 2100, "ReportingServiceInvalidReportId", "id");
        };
        report.polls += 1;
        if self.report_error.load(Ordering::SeqCst) {
            return ok(json!({"ReportRequestStatus": {"Status": "Error", "ReportDownloadUrl": null}}));
        }
        if self.never_ready.load(Ordering::SeqCst)
            || report.polls <= self.pending_polls.load(Ordering::SeqCst)
        {
            return ok(json!({"ReportRequestStatus": {"Status": "Pending", "ReportDownloadUrl": null}}));
        }
        let report = report.clone();
        drop(reports);
        // No data: Success without a link.
        let url = if self.rows(&report).is_empty() {
            Value::Null
        } else {
            json!(format!("{}/download/{id}?{SIGNATURE}", self.endpoint.lock().unwrap()))
        };
        ok(json!({"ReportRequestStatus": {"Status": "Success", "ReportDownloadUrl": url}}))
    }

    /// The report's rows, each a map of column to value.
    fn rows(&self, r: &Report) -> Vec<HashMap<&'static str, String>> {
        let mut out = Vec::new();
        let mut d = r.start;
        while d <= r.end {
            if r.kind == "CampaignPerformanceReportRequest" {
                for (id, _) in campaigns_of(&r.account) {
                    if id == "7100013" {
                        continue;
                    }
                    out.push(self.row(r, d, id, None));
                }
            } else {
                for k in keywords_of(&r.account) {
                    out.push(self.row(r, d, k.0, Some(k)));
                }
            }
            d += chrono::Duration::days(1);
        }
        out
    }

    fn row(
        &self,
        r: &Report,
        d: NaiveDate,
        campaign: &str,
        keyword: Option<(&str, &str, &str, &str)>,
    ) -> HashMap<&'static str, String> {
        let measured = keyword.map_or(campaign, |k| k.2);
        let mut row: HashMap<&'static str, String> = HashMap::new();
        row.insert("TimePeriod", ymd(d));
        row.insert("AccountId", r.account.clone());
        row.insert("CampaignId", campaign.to_string());
        row.insert("CampaignName", campaign_name(campaign));
        if let Some((_, group, id, text)) = keyword {
            row.insert("AdGroupId", group.to_string());
            row.insert("AdGroupName", format!("Group {group}"));
            row.insert("KeywordId", id.to_string());
            row.insert("Keyword", text.to_string());
        }
        // Over a thousand: FormatVersion 2.0 has no thousands separator.
        row.insert("Impressions", self.impressions(measured, d).to_string());
        row.insert("Clicks", "10".to_string());
        row.insert("Spend", format!("{}.25", d.day()));
        row.insert("ConversionsQualified", "2.00".to_string());
        row.insert("Revenue", "35.50".to_string());
        row.insert("CurrencyCode", currency_of(&r.account).to_string());
        row
    }

    /// The zipped CSV of report `r<i>`, with its header and footer rows.
    fn download(&self, id: &str, target: &str) -> MockResponse {
        if !target.ends_with(SIGNATURE) {
            return MockResponse::json(403, "application/xml", json!("AuthenticationFailed"));
        }
        let i: usize = id.trim_start_matches('r').parse().unwrap();
        let report = self.reports.lock().unwrap()[i].clone();
        let rows = self.rows(&report);
        let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        let mut csv = String::from("\u{feff}");
        csv.push_str(&format!(
            "\"Report Name: cube\"\r\n\"Report Time: {}, {}\"\r\n\"Time Zone: (GMT-08:00) Pacific Time (US & Canada); Tijuana\"\r\n\
             \"Last Completed Available Day: 6/15/2026 10:15:00 PM (GMT)\"\r\n\
             \"Last Completed Available Hour: 6/15/2026 10:15:00 PM (GMT)\"\r\n\
             \"Report Aggregation: Daily\"\r\n\"Report Filter: \"\r\n\"Potential Incomplete Data: true\"\r\n\
             \"Rows: {}\"\r\n\r\n",
            report.start,
            report.end,
            rows.len()
        ));
        let header: Vec<String> = report.columns.iter().map(|c| quote(c)).collect();
        csv.push_str(&header.join(","));
        csv.push_str("\r\n");
        for row in &rows {
            let fields: Vec<String> = report
                .columns
                .iter()
                .map(|c| quote(row.get(c.as_str()).map(String::as_str).unwrap_or("")))
                .collect();
            csv.push_str(&fields.join(","));
            csv.push_str("\r\n");
        }
        csv.push_str("\r\n\"\u{a9}2026 Microsoft Corporation. All rights reserved. \"\r\n");
        MockResponse {
            status: 200,
            headers: vec![("Content-Type".into(), "application/x-zip-compressed".into())],
            body: zipped(&format!("{id}.csv"), csv.as_bytes()),
        }
    }
}

/// `bytes` as the one deflated file `name` of a zip.
fn zipped(name: &str, bytes: &[u8]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut zip = zip::ZipWriter::new(&mut out);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(name, options).unwrap();
        zip.write_all(bytes).unwrap();
        zip.finish().unwrap();
    }
    out.into_inner()
}

async fn serve(fake: Arc<Fake>) -> MockServer {
    let handler = fake.clone();
    let server = MockServer::start(move |request| handler.answer(request)).await;
    *fake.endpoint.lock().unwrap() = server.endpoint.clone();
    server
}

async fn rows(driver: &ApiDriver<MicrosoftAdsSource>, sql: &str) -> Vec<Vec<Value>> {
    driver
        .query(sql, &[], &QueryOptions::default())
        .await
        .unwrap()
        .rows
}

fn as_i64(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .or_else(|| v.as_f64().map(|f| f as i64))
        .unwrap_or_else(|| panic!("not a number: {v}"))
}

fn as_f64(v: &Value) -> f64 {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        .unwrap_or_else(|| panic!("not a number: {v}"))
}

async fn count(driver: &ApiDriver<MicrosoftAdsSource>, sql: &str) -> i64 {
    as_i64(&rows(driver, sql).await[0][0])
}

fn assert_no_secret(text: &str) {
    for secret in [CLIENT_SECRET, DEV_TOKEN, REFRESH, ISSUED_AT, ISSUED_RT, SIGNATURE] {
        assert!(!text.contains(secret), "{text}");
    }
}

/// What the token file says.
fn kept(path: &Path) -> (String, String, u64) {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    (
        v["access_token"].as_str().unwrap().to_string(),
        v["refresh_token"].as_str().unwrap().to_string(),
        v["renew_at"].as_u64().unwrap(),
    )
}

/// `test_connection`'s live read alone (a `test_connection` also starts a
/// refresh in the background, whose calls would mix with the test's).
async fn probe(driver: &ApiDriver<MicrosoftAdsSource>) -> Result<()> {
    driver.source().probe().await
}

async fn impressions_on(
    driver: &ApiDriver<MicrosoftAdsSource>,
    table: &str,
    key: &str,
    id: &str,
    d: NaiveDate,
) -> i64 {
    count(
        driver,
        &format!(
            "SELECT impressions FROM microsoftads.{table} WHERE {key} = '{id}' AND date = DATE '{}'",
            ymd(d)
        ),
    )
    .await
}

#[tokio::test]
async fn microsoftads_fetches_campaigns_and_daily_reports() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    if let Some(e) = driver.last_refresh_error() {
        panic!("{e}");
    }
    let mut seen = driver.visible_entities();
    seen.sort();
    assert_eq!(seen, ACCOUNTS);

    // Every API call carries the access token, the developer token, the
    // customer and the account it is about.
    let at1 = format!("{ISSUED_AT}1");
    for c in fake.calls().iter().filter(|c| c.path.contains("/v13/")) {
        assert_eq!(c.method, "POST");
        assert_eq!(c.bearer().as_deref(), Some(at1.as_str()), "{}", c.path);
        assert_eq!(c.headers["developertoken"], DEV_TOKEN);
        assert_eq!(c.headers["customerid"], CUSTOMER);
        assert!(ACCOUNTS.contains(&c.headers["customeraccountid"].as_str()));
    }

    // Submit → Poll (Pending twice, then Success) → the zip downloaded once.
    let reports = fake.reports.lock().unwrap().clone();
    assert!(!reports.is_empty());
    for r in &reports {
        assert_eq!(r.polls, 3, "{r:?}");
    }
    let downloads = fake
        .calls()
        .iter()
        .filter(|c| c.path.starts_with("/download/"))
        .count();
    let with_rows = reports.iter().filter(|r| !fake.rows(r).is_empty()).count();
    assert_eq!(downloads, with_rows);
    // Windows: 90 days back to today, 30 days per report, per account and
    // table.
    let campaign_reports: Vec<&Report> = reports
        .iter()
        .filter(|r| r.kind == "CampaignPerformanceReportRequest" && r.account == ACCOUNTS[0])
        .collect();
    let windows: Vec<(NaiveDate, NaiveDate)> =
        campaign_reports.iter().map(|r| (r.start, r.end)).collect();
    assert_eq!(
        windows,
        [
            (day(90), day(61)),
            (day(60), day(31)),
            (day(30), day(1)),
            (day(0), day(0))
        ]
    );
    let submit = fake.calls_to("/GenerateReport/Submit").remove(0);
    let request = &submit.body["ReportRequest"];
    assert_eq!(request["Aggregation"], "Daily");
    assert_eq!(request["Format"], "Csv");
    assert_eq!(request["FormatVersion"], "2.0");
    let columns: Vec<&str> = request["Columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    for c in ["TimePeriod", "CampaignId", "Spend", "ConversionsQualified", "Revenue", "CurrencyCode"] {
        assert!(columns.contains(&c), "{columns:?}");
    }

    // campaign_daily: the two delivering campaigns of the first account and
    // the one of the second, every day; the account without campaigns has
    // no rows (no fake zeros).
    let n = |account: &str| {
        format!("SELECT count(*) FROM microsoftads.campaign_daily WHERE account_id = '{account}'")
    };
    assert_eq!(count(&driver, &n(ACCOUNTS[0])).await, 2 * 91);
    assert_eq!(count(&driver, &n(ACCOUNTS[1])).await, 91);
    assert_eq!(count(&driver, &n(ACCOUNTS[2])).await, 0);
    let row = rows(
        &driver,
        &format!(
            "SELECT campaign_name, impressions, clicks, spend, conversions, revenue, currency, \
             CAST(date AS VARCHAR) FROM microsoftads.campaign_daily \
             WHERE campaign_id = '7100012' AND date = DATE '{}'",
            ymd(day(3))
        ),
    )
    .await
    .remove(0);
    assert_eq!(row[0], "Shoes, \"Sale\"");
    assert_eq!(as_i64(&row[1]), fake.impressions("7100012", day(3)));
    assert_eq!(as_i64(&row[2]), 10);
    assert!((as_f64(&row[3]) - (day(3).day() as f64 + 0.25)).abs() < 1e-9);
    assert!((as_f64(&row[4]) - 2.0).abs() < 1e-9);
    assert!((as_f64(&row[5]) - 35.5).abs() < 1e-9);
    assert_eq!(row[6], "USD");
    assert_eq!(row[7], ymd(day(3)));
    assert_eq!(
        count(
            &driver,
            "SELECT count(*) FROM microsoftads.campaign_daily WHERE currency = 'EUR'"
        )
        .await,
        91
    );

    // keyword_daily.
    let row = rows(
        &driver,
        &format!(
            "SELECT account_id, campaign_id, ad_group_id, ad_group_name, keyword, impressions \
             FROM microsoftads.keyword_daily WHERE keyword_id = '9100012' AND date = DATE '{}'",
            ymd(day(0))
        ),
    )
    .await
    .remove(0);
    assert_eq!(row[0], ACCOUNTS[0]);
    assert_eq!(row[1], "7100011");
    assert_eq!(row[2], "8100011");
    assert_eq!(row[3], "Group 8100011");
    assert_eq!(row[4], "shoes, \"cheap\"");
    assert_eq!(as_i64(&row[5]), fake.impressions("9100012", day(0)));
    assert_eq!(
        count(&driver, "SELECT count(*) FROM microsoftads.keyword_daily").await,
        3 * 91
    );

    // campaigns: every type, each campaign once.
    let types: HashSet<String> = fake
        .calls_to("/Campaigns/QueryByAccountId")
        .iter()
        .filter_map(|c| c.body["CampaignType"].as_str().map(str::to_string))
        .collect();
    for t in ["Search", "Shopping", "Audience", "PerformanceMax", "Hotel", "App"] {
        assert!(types.contains(t), "{types:?}");
    }
    assert_eq!(count(&driver, "SELECT count(*) FROM microsoftads.campaigns").await, 4);
    let row = rows(
        &driver,
        "SELECT account_id, name, status, campaign_type, budget_type, daily_budget, time_zone \
         FROM microsoftads.campaigns WHERE campaign_id = '7100013'",
    )
    .await
    .remove(0);
    assert_eq!(row[0], ACCOUNTS[0]);
    assert_eq!(row[1], "Campaign 7100013");
    assert_eq!(row[2], "Active");
    assert_eq!(row[3], "PerformanceMax");
    assert_eq!(row[4], "DailyBudgetStandard");
    assert!((as_f64(&row[5]) - 25.5).abs() < 1e-9);
    assert_eq!(row[6], "BrasiliaTimeZone");
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_refetches_the_last_14_days() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    fake.phase.store(1, Ordering::SeqCst);
    fake.reports.lock().unwrap().clear();
    driver.refresh_now().await.unwrap();
    // One report per account with data and table: the newest date stored
    // (today) minus 14 days, to today. The account without data has no
    // newest date: its whole window is asked again.
    let reports = fake.reports.lock().unwrap().clone();
    for r in reports.iter().filter(|r| r.account != ACCOUNTS[2]) {
        assert_eq!((r.start, r.end), (day(14), day(0)), "{r:?}");
    }
    assert_eq!(reports.iter().filter(|r| r.account != ACCOUNTS[2]).count(), 2 * 2);
    let idle: Vec<_> = reports.iter().filter(|r| r.account == ACCOUNTS[2]).collect();
    assert_eq!(idle.len(), 2 * 4);
    assert_eq!(idle[0].start, day(90));
    assert_eq!(
        impressions_on(&driver, "campaign_daily", "campaign_id", "7100011", day(14)).await,
        fake.impressions("7100011", day(14))
    );
    fake.phase.store(0, Ordering::SeqCst);
    assert_eq!(
        impressions_on(&driver, "keyword_daily", "keyword_id", "9100021", day(15)).await,
        fake.impressions("9100021", day(15))
    );
    assert_eq!(
        count(&driver, "SELECT count(*) FROM microsoftads.campaign_daily").await,
        3 * 91
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn microsoftads_windows_respect_the_report_retention() {
    let t = today();
    // Without data: `days` back, at most the retention (with a margin).
    assert_eq!(first_day(t, 90, None), t - chrono::Duration::days(90));
    assert_eq!(
        first_day(t, MAX_DAYS, None),
        t - chrono::Duration::days(i64::from(READ_DAYS))
    );
    assert!(READ_DAYS < 1095);
    // With data: 14 days before the newest date stored, never before the
    // floor (an idle connection resumes instead of asking for a day
    // Microsoft no longer keeps).
    assert_eq!(
        first_day(t, 90, Some(t - chrono::Duration::days(3))),
        t - chrono::Duration::days(17)
    );
    assert_eq!(
        first_day(t, 90, Some(t - chrono::Duration::days(2000))),
        t - chrono::Duration::days(90)
    );
    assert_eq!(REFETCH_DAYS, 14);
}

#[tokio::test]
async fn microsoftads_a_report_not_ready_in_time_keeps_the_old_rows() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    driver_at(&env, T0).refresh_now().await.unwrap();
    let before = count(
        &driver_at(&env, T0 + 1),
        "SELECT count(*) FROM microsoftads.campaign_daily",
    )
    .await;
    assert_eq!(before, 3 * 91);

    // Never ready: each report waits at most the limit, then that chunk
    // fails and its rows stay.
    fake.never_ready.store(true, Ordering::SeqCst);
    fake.phase.store(1, Ordering::SeqCst);
    fake.clear();
    let driver = driver_with(&env, T0 + 10, |c| {
        c.report_timeout = std::time::Duration::from_millis(60)
    });
    let started = std::time::Instant::now();
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(started.elapsed() < std::time::Duration::from_secs(20));
    assert!(err.contains("not ready"), "{err}");
    assert!(!driver.source().denies_access(&DriverError::Connection {
        pool_name: "microsoftads".into(),
        message: err.clone()
    }));
    let polls = fake.calls_to("/GenerateReport/Poll").len();
    assert!(polls >= 2 * ACCOUNTS.len(), "{polls}");
    assert!(fake.calls().iter().all(|c| !c.path.starts_with("/download/")));
    fake.phase.store(0, Ordering::SeqCst);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM microsoftads.campaign_daily").await,
        before
    );
    assert_eq!(
        impressions_on(&driver, "campaign_daily", "campaign_id", "7100011", day(2)).await,
        fake.impressions("7100011", day(2))
    );

    // A report that ends in Error fails its chunk too.
    fake.never_ready.store(false, Ordering::SeqCst);
    fake.report_error.store(true, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err().to_string();
    assert!(err.contains("Error"), "{err}");
    assert_eq!(
        count(&driver, "SELECT count(*) FROM microsoftads.keyword_daily").await,
        3 * 91
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn microsoftads_reads_a_report_with_its_header_and_footer_rows() {
    let csv = "\u{feff}\"Report Name: cube\"\r\n\"Report Time: 6/1/2026, 6/2/2026\"\r\n\
               \"Time Zone: (GMT-08:00) Pacific Time (US & Canada); Tijuana\"\r\n\
               \"Report Aggregation: Daily\"\r\n\"Report Filter: \"\r\n\
               \"Potential Incomplete Data: true\"\r\n\"Rows: 3\"\r\n\r\n\
               \"TimePeriod\",\"CampaignId\",\"CampaignName\",\"Impressions\",\"Spend\"\r\n\
               \"2026-06-01\",\"71\",\"a, \"\"b\"\"\",\"1,234\",\"5.25\"\r\n\
               \"2026-06-02\",\"71\",\"line\nbreak\",\"7\",\"--\"\r\n\
               \"2026-06-02\",\"72\",\"\",\"0\",\"0.00\"\r\n\r\n\
               \"\u{a9}2026 Microsoft Corporation. All rights reserved. \"\r\n";
    let rows = report_rows(csv).unwrap();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0]["TimePeriod"], "2026-06-01");
    assert_eq!(rows[0]["CampaignName"], "a, \"b\"");
    assert_eq!(rows[1]["CampaignName"], "line\nbreak");
    assert_eq!(report_number(&rows[0]["Impressions"]), Some(1234.0));
    assert_eq!(report_number(&rows[0]["Spend"]), Some(5.25));
    assert_eq!(report_number(&rows[1]["Spend"]), None);
    assert_eq!(report_number(&rows[2]["Spend"]), Some(0.0));

    // Without the header and footer rows (as requested).
    let bare = "\"TimePeriod\",\"Clicks\"\r\n\"2026-06-01\",\"3\"\r\n";
    let rows = report_rows(bare).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["Clicks"], "3");
    // No data rows.
    assert!(report_rows("\"TimePeriod\",\"Clicks\"\r\n").unwrap().is_empty());

    // A cut download: fewer rows than the header says.
    let cut = "\"Rows: 2\"\r\n\r\n\"TimePeriod\",\"Clicks\"\r\n\"2026-06-01\",\"3\"\r\n";
    assert!(report_rows(cut).is_err());
    // A row of another width is no report row.
    let odd = "\"TimePeriod\",\"Clicks\"\r\n\"2026-06-01\",\"3\",\"x\"\r\n";
    assert!(report_rows(odd).is_err());
    // No header row.
    assert!(report_rows("\"Report Name: x\"\r\n").is_err());
}

#[test]
fn microsoftads_unzips_the_one_csv_of_a_download() {
    let bytes = zipped("r1.csv", b"\"TimePeriod\"\r\n");
    assert_eq!(unzip_report(&bytes).unwrap(), "\"TimePeriod\"\r\n");
    assert!(unzip_report(b"not a zip").is_err());
    let empty = {
        let mut out = std::io::Cursor::new(Vec::new());
        zip::ZipWriter::new(&mut out).finish().unwrap();
        out.into_inner()
    };
    assert!(unzip_report(&empty).is_err());
}

#[tokio::test]
async fn microsoftads_a_report_without_data_empties_its_range() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    // Seed a row of the third account (no campaigns) inside the window: the
    // report says no data (Success without a link), so it is removed.
    let entity = ACCOUNTS[2].to_string();
    let store = driver.entity_store(&entity);
    let columns = driver.source().columns("campaign_daily");
    let mut stale = vec![json!(ymd(day(3))), json!(ACCOUNTS[2]), json!("7199999")];
    stale.extend((3..columns.len()).map(|_| Value::Null));
    store.write("campaign_daily", &columns, vec![stale]).await.unwrap();
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM microsoftads.campaign_daily WHERE account_id = '{}'", ACCOUNTS[2])
        )
        .await,
        1
    );
    driver.refresh_now().await.unwrap();
    assert_eq!(
        count(
            &driver,
            &format!("SELECT count(*) FROM microsoftads.campaign_daily WHERE account_id = '{}'", ACCOUNTS[2])
        )
        .await,
        0
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_a_failing_account_keeps_its_rows_and_not_the_others() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let driver = driver_for(&server.endpoint, &cache);
    driver.refresh_now().await.unwrap();
    let n = |account: &str| {
        format!("SELECT count(*) FROM microsoftads.campaign_daily WHERE account_id = '{account}'")
    };
    let before = count(&driver, &n(ACCOUNTS[0])).await;
    assert_eq!(before, 2 * 91);

    *fake.failing.lock().unwrap() = Some(ACCOUNTS[0].to_string());
    fake.phase.store(1, Ordering::SeqCst);
    let err = driver.refresh_now().await.unwrap_err();
    assert!(!driver.source().denies_access(&err), "{err}");
    // Its rows stay (an outage is no refusal); the other's are updated.
    assert_eq!(count(&driver, &n(ACCOUNTS[0])).await, before);
    assert_eq!(
        count(&driver, "SELECT count(*) FROM microsoftads.campaigns").await,
        4
    );
    assert_eq!(
        impressions_on(&driver, "campaign_daily", "campaign_id", "7100021", day(2)).await,
        fake.impressions("7100021", day(2))
    );
    fake.phase.store(0, Ordering::SeqCst);
    assert_eq!(
        impressions_on(&driver, "campaign_daily", "campaign_id", "7100011", day(2)).await,
        fake.impressions("7100011", day(2))
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_rotates_the_refresh_token_and_keeps_it_after_a_restart() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);

    // First sight: renewed at once with the configured refresh token.
    let driver = driver_at(&env, T0);
    probe(&driver).await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH]);
    let token_call = fake.calls_to("/token").remove(0);
    assert_eq!(token_call.method, "POST");
    assert_eq!(token_call.form["grant_type"], "refresh_token");
    assert_eq!(token_call.form["client_id"], CLIENT_ID);
    assert_eq!(
        token_call.form["scope"],
        "https://ads.microsoft.com/msads.manage offline_access"
    );
    let (at1, rt1) = (format!("{ISSUED_AT}1"), format!("{ISSUED_RT}1"));
    assert_eq!(fake.bearers(), [at1.clone()]);
    // The next renewal: five minutes before the access token expires.
    let config = driver.source().microsoftads_config().clone();
    let path = config.secrets_dir.join(TOKEN_FILE);
    assert_eq!(kept(&path), (at1.clone(), rt1.clone(), T0 + RENEW_AFTER));
    assert_no_secret(&format!("{:?}", driver.source()));
    // Outside every DuckDB directory, private.
    assert!(!config.secrets_dir.starts_with(&config.cache_dir));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&config.secrets_dir), 0o700);
    }

    // A restart before it is due: the kept access token, no renewal (the
    // configured refresh token is spent).
    assert!(!fake.refreshable.lock().unwrap().contains(REFRESH));
    fake.clear();
    let driver = driver_at(&env, T0 + RENEW_AFTER - 1);
    probe(&driver).await.unwrap();
    assert!(fake.refreshes().is_empty());
    assert_eq!(fake.bearers(), [at1.clone()]);

    // Due: the rotated refresh token is the one sent.
    fake.clear();
    let t1 = T0 + RENEW_AFTER;
    let driver = driver_at(&env, t1);
    probe(&driver).await.unwrap();
    assert_eq!(fake.refreshes(), [rt1]);
    let (at2, rt2) = (format!("{ISSUED_AT}2"), format!("{ISSUED_RT}2"));
    assert_eq!(fake.bearers(), [at2.clone()]);
    assert_eq!(kept(&path), (at2, rt2.clone(), t1 + RENEW_AFTER));

    // A renewal that does not rotate keeps the refresh token it sent.
    fake.rotate.store(false, Ordering::SeqCst);
    fake.clear();
    probe(&driver_at(&env, t1 + RENEW_AFTER)).await.unwrap();
    assert_eq!(fake.refreshes(), [rt2.clone()]);
    let (_, rt, _) = kept(&path);
    assert_eq!(rt, rt2);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_two_instances_do_not_strand_each_other() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    // The running driver and a `test_connection` driver of the same
    // settings, both with tokens in memory.
    let running = driver_at(&env, T0);
    probe(&running).await.unwrap();
    let checker = driver_at(&env, T0);
    probe(&checker).await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH]);

    // The running one renews (the refresh token rotates)...
    let t1 = T0 + RENEW_AFTER;
    running.source().set_now(Some(t1));
    probe(&running).await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH.to_string(), format!("{ISSUED_RT}1")]);
    // ...then the other, whose memory holds the spent refresh token: it
    // reads the kept tokens first and renews with the rotated one.
    let t2 = t1 + RENEW_AFTER;
    checker.source().set_now(Some(t2));
    fake.clear();
    probe(&checker).await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}2")]);
    assert_eq!(fake.bearers(), [format!("{ISSUED_AT}3")]);
    assert!(checker.source().last_renewal_error().is_none());
    // And the first one, in turn, takes the newest kept tokens.
    fake.clear();
    running.source().set_now(Some(t2 + 1));
    probe(&running).await.unwrap();
    assert!(fake.refreshes().is_empty());
    assert_eq!(fake.bearers(), [format!("{ISSUED_AT}3")]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_a_refused_renewal_reads_the_kept_tokens_again() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let driver = driver_at(&env, T0);
    probe(&driver).await.unwrap();
    let path = driver.source().microsoftads_config().secrets_dir.join(TOKEN_FILE);

    // Another process renewed at the same time: the token endpoint refuses
    // this one's refresh token, and that process's tokens land in the file
    // meanwhile. They are read again and used.
    let (other_at, other_rt) = ("EwB-issued-access-secret-other", "M.C1_rotated-refresh-secret-other");
    fake.valid.lock().unwrap().insert(other_at.to_string());
    fake.refreshable.lock().unwrap().clear();
    fake.refreshable.lock().unwrap().insert(other_rt.to_string());
    let t1 = T0 + RENEW_AFTER;
    let record = json!({"access_token": other_at, "refresh_token": other_rt, "renew_at": t1 + 100});
    let file = path.clone();
    *fake.on_refused.lock().unwrap() = Some(Box::new(move || {
        std::fs::write(&file, record.to_string()).unwrap();
    }));
    fake.clear();
    driver.source().set_now(Some(t1));
    probe(&driver).await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    assert_eq!(fake.bearers(), [other_at.to_string()]);
    assert!(driver.source().last_renewal_error().is_none());

    // Due again: the other process's refresh token is the one sent.
    fake.clear();
    driver.source().set_now(Some(t1 + 100));
    probe(&driver).await.unwrap();
    assert_eq!(fake.refreshes(), [other_rt.to_string()]);
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_a_failed_renewal_keeps_the_working_token() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    probe(&driver_at(&env, T0)).await.unwrap();
    let at1 = format!("{ISSUED_AT}1");

    // Due, but the token endpoint refuses (and echoes the token): the
    // working access token is used, the error is redacted, the next refresh
    // tries again.
    fake.refreshable.lock().unwrap().clear();
    fake.clear();
    let driver = driver_at(&env, T0 + RENEW_AFTER);
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    assert_eq!(fake.bearers(), [at1.clone()]);
    let e = driver.source().last_renewal_error().expect("the renewal's error");
    assert!(e.contains("invalid_grant"), "{e}");
    assert!(e.contains("[redacted]"), "{e}");
    assert!(!e.contains("Trace ID"), "{e}");
    assert_no_secret(&e);
    assert!(driver.last_refresh_error().is_none());
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    // Accepted again: renewed.
    fake.refreshable.lock().unwrap().insert(format!("{ISSUED_RT}1"));
    fake.clear();
    driver.refresh_now().await.unwrap();
    assert_eq!(fake.bearers(), [format!("{ISSUED_AT}2")]);
    assert!(driver.source().last_renewal_error().is_none());
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_renews_an_access_token_refused_as_expired() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    probe(&driver_at(&env, T0)).await.unwrap();
    // The kept access token is revoked before it is due.
    fake.valid.lock().unwrap().clear();
    fake.clear();
    let driver = driver_at(&env, T0 + 10);
    probe(&driver).await.unwrap();
    assert_eq!(fake.refreshes(), [format!("{ISSUED_RT}1")]);
    assert_eq!(
        fake.bearers(),
        [format!("{ISSUED_AT}1"), format!("{ISSUED_AT}2")]
    );
    let _ = std::fs::remove_dir_all(&cache);
}

#[tokio::test]
async fn microsoftads_auth_error_reaches_test_connection() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    // A refresh token Microsoft refuses.
    fake.refreshable.lock().unwrap().clear();
    let driver = driver_for(&server.endpoint, &cache);
    let err = driver.test_connection().await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("Microsoft Advertising"), "{text}");
    assert!(text.contains("invalid_grant"), "{text}");
    assert_no_secret(&text);
    assert!(driver.source().denies_access(&err));

    // A developer token Microsoft refuses.
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache2 = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache2);
    env.insert(
        "CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN".into(),
        "msa-other-developer-token".into(),
    );
    let driver = driver_at(&env, T0);
    let err = driver.test_connection().await.unwrap_err();
    let text = err.to_string();
    assert!(text.contains("Microsoft Advertising (401)"), "{text}");
    assert!(text.contains("InvalidCredentials"), "{text}");
    assert!(!text.contains("msa-other-developer-token"), "{text}");
    assert!(driver.source().denies_access(&err));
    let _ = std::fs::remove_dir_all(&cache);
    let _ = std::fs::remove_dir_all(&cache2);
}

#[tokio::test]
async fn microsoftads_checks_each_account_with_its_own_read() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let mut env = env_for(&server.endpoint, &cache);
    env.insert(
        "CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS".into(),
        format!("{}, {}", ACCOUNTS[1], "150000999"),
    );
    let driver = driver_at(&env, T0);
    assert_eq!(driver.source().entities(), [ACCOUNTS[1], "150000999"]);
    assert!(!driver.source().discovers_entities());
    driver.source().verify_entity(ACCOUNTS[1]).await.unwrap();
    let check = fake.calls().last().unwrap().clone();
    assert_eq!(check.path, "/CampaignManagement/v13/Campaigns/QueryByAccountId");
    assert_eq!(check.body["AccountId"], ACCOUNTS[1]);
    assert_eq!(check.headers["customeraccountid"], ACCOUNTS[1]);
    // An account the user may not read: refused.
    let err = driver.source().verify_entity("150000999").await.unwrap_err();
    assert!(driver.source().denies_access(&err), "{err}");
    assert!(err.to_string().contains("CampaignServiceInvalidAccountId"), "{err}");
    // An outage is no refusal.
    *fake.failing.lock().unwrap() = Some(ACCOUNTS[1].to_string());
    let err = driver.source().verify_entity(ACCOUNTS[1]).await.unwrap_err();
    assert!(!driver.source().denies_access(&err), "{err}");
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn microsoftads_errors_are_classified() {
    let cache = scratch_dir();
    let source = MicrosoftAdsSource::new(config(&env_for("http://127.0.0.1:1", &cache)).unwrap());
    let err = |m: &str| DriverError::Connection {
        pool_name: "microsoftads".into(),
        message: m.into(),
    };
    assert!(source.denies_access(&err("Microsoft Advertising (401): Authentication failed. (InvalidCredentials, code 105)")));
    assert!(source.denies_access(&err("Microsoft Advertising (400): The user is not authorized. (UserIsNotAuthorized, code 106)")));
    assert!(source.denies_access(&err("Microsoft Advertising (400): x (CampaignServiceInvalidAccountId, code 1102)")));
    assert!(source.denies_access(&err("Microsoft Advertising (400): invalid_grant: AADSTS70000: expired")));
    assert!(!source.denies_access(&err("Microsoft Advertising (400): too many (CallRateExceeded, code 117) [rate limited]")));
    assert!(!source.denies_access(&err("Microsoft Advertising (500): An internal error has occurred. (InternalError, code 0)")));
    assert!(!source.denies_access(&err("Microsoft Advertising: the report was not ready within 600 s")));
    assert!(microsoftads_rate_limited(429, "{}"));
    assert!(microsoftads_rate_limited(
        400,
        r#"{"Type":"AdApiFaultDetail","Errors":[{"Code":117,"ErrorCode":"CallRateExceeded","Message":"m"}]}"#
    ));
    assert!(microsoftads_rate_limited(
        500,
        r#"{"Type":"ApiFaultDetail","OperationErrors":[{"Code":117,"ErrorCode":"CallRateExceeded","Message":"m"}]}"#
    ));
    assert!(!microsoftads_rate_limited(
        401,
        r#"{"Type":"AdApiFaultDetail","Errors":[{"Code":105,"ErrorCode":"InvalidCredentials","Message":"m"}]}"#
    ));
    assert!(!microsoftads_rate_limited(200, "PK\u{3}\u{4}binary"));
    assert_eq!(
        microsoftads_message(
            r#"{"TrackingId":"t","Type":"AdApiFaultDetail","Errors":[{"Code":105,"Detail":null,"ErrorCode":"InvalidCredentials","Message":"Authentication failed."}]}"#
        ),
        "Authentication failed. (InvalidCredentials, code 105)"
    );
    assert_eq!(
        microsoftads_message(
            r#"{"Type":"ApiFaultDetail","BatchErrors":[],"OperationErrors":[{"Code":1102,"ErrorCode":"CampaignServiceInvalidAccountId","Message":"The account identifier is not valid."}]}"#
        ),
        "The account identifier is not valid. (CampaignServiceInvalidAccountId, code 1102)"
    );
    assert_eq!(
        microsoftads_message(
            "{\"error\":\"invalid_grant\",\"error_description\":\"AADSTS70000: expired.\\r\\nTrace ID: 1\"}"
        ),
        "invalid_grant: AADSTS70000: expired."
    );
}

#[tokio::test]
async fn microsoftads_rate_limits_are_retried_and_marked() {
    let fake = Fake::new();
    let server = serve(fake.clone()).await;
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let tokens = fake.clone();
    let limited = MockServer::start(move |request| {
        if request.target.starts_with("/token") {
            return tokens.answer(request);
        }
        seen.fetch_add(1, Ordering::SeqCst);
        fault(
            400,
            117,
            "CallRateExceeded",
            "You have exceeded the number of calls that you are allowed to make in a minute.",
        )
    })
    .await;
    let cache = scratch_dir();
    let mut env = env_for(&limited.endpoint, &cache);
    env.insert(
        "CUBEJS_DB_MICROSOFTADS_TOKEN_URL".into(),
        format!("{}/token", server.endpoint),
    );
    let driver = driver_at(&env, T0);
    let err = driver.test_connection().await.unwrap_err();
    assert!(err.to_string().contains(crate::api::http::LIMITED_MARK), "{err}");
    assert!(!driver.source().denies_access(&err));
    assert_eq!(calls.load(Ordering::SeqCst), 4);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn microsoftads_config_checks_its_settings() {
    let cache = scratch_dir();
    let base = env_for("http://127.0.0.1:1", &cache);
    let with = |changes: &[(&str, Option<&str>)]| {
        let mut env = base.clone();
        for (k, v) in changes {
            match v {
                Some(v) => env.insert(k.to_string(), v.to_string()),
                None => env.remove(*k),
            };
        }
        config(&env)
    };
    let c = with(&[]).unwrap();
    assert_eq!(c.days, 90);
    assert_eq!(c.account_ids, ACCOUNTS);
    assert_eq!(c.customer_id, CUSTOMER);
    assert_eq!(c.reporting_url, "http://127.0.0.1:1");
    assert_eq!(c.campaign_url, "http://127.0.0.1:1");
    assert_eq!(c.token_url, "http://127.0.0.1:1/token");
    assert_eq!(c.api_version, "v13");
    assert_eq!(c.report_timeout, std::time::Duration::from_secs(600));
    for var in [
        "CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN",
        "CUBEJS_DB_MICROSOFTADS_CLIENT_ID",
        "CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN",
        "CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID",
        "CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS",
    ] {
        let err = with(&[(var, None)]).unwrap_err().to_string();
        assert!(err.contains(var), "{err}");
        assert_no_secret(&err);
    }
    // The client secret is optional (a public client).
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_CLIENT_SECRET", None)])
        .unwrap()
        .client_secret
        .is_none());
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN", Some("a b"))]).is_err());
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_CUSTOMER_ID", Some("12x"))]).is_err());
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS", Some("12,x"))]).is_err());
    assert_eq!(
        with(&[("CUBEJS_DB_MICROSOFTADS_ACCOUNT_IDS", Some(" 12, 34,12 "))])
            .unwrap()
            .account_ids,
        ["12", "34"]
    );
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_DAYS", Some("0"))]).is_err());
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_DAYS", Some("1096"))]).is_err());
    assert_eq!(
        with(&[("CUBEJS_DB_MICROSOFTADS_DAYS", Some("1095"))]).unwrap().days,
        1095
    );
    assert_eq!(
        with(&[("CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS", Some("30"))])
            .unwrap()
            .report_timeout,
        std::time::Duration::from_secs(30)
    );
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS", Some("0"))]).is_err());
    assert!(with(&[("CUBEJS_DB_MICROSOFTADS_REPORT_TIMEOUT_SECONDS", Some("soon"))]).is_err());
    // Each URL on its own.
    let own = with(&[
        ("CUBEJS_DB_MICROSOFTADS_API_URL", None),
        ("CUBEJS_DB_MICROSOFTADS_TOKEN_URL", None),
        ("CUBEJS_DB_MICROSOFTADS_REPORTING_URL", Some("http://r/")),
        ("CUBEJS_DB_MICROSOFTADS_CAMPAIGN_URL", Some("http://c")),
        ("CUBEJS_DB_MICROSOFTADS_API_VERSION", Some("v14")),
    ])
    .unwrap();
    assert_eq!(own.reporting_url, "http://r");
    assert_eq!(own.campaign_url, "http://c");
    assert_eq!(own.api_version, "v14");
    let unset = with(&[
        ("CUBEJS_DB_MICROSOFTADS_API_URL", None),
        ("CUBEJS_DB_MICROSOFTADS_TOKEN_URL", None),
    ])
    .unwrap();
    assert_eq!(unset.reporting_url, "https://reporting.api.bingads.microsoft.com");
    assert_eq!(unset.campaign_url, "https://campaign.api.bingads.microsoft.com");
    assert_eq!(
        unset.token_url,
        "https://login.microsoftonline.com/common/oauth2/v2.0/token"
    );
    // Another refresh token: another cache and secrets directory; the same
    // settings: the same.
    let other = with(&[("CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN", Some("M.C1_other"))]).unwrap();
    assert_ne!(other.cache_dir, c.cache_dir);
    assert_ne!(other.secrets_dir, c.secrets_dir);
    assert_eq!(with(&[]).unwrap().secrets_dir, c.secrets_dir);
}

#[test]
fn microsoftads_fingerprint_is_the_configured_credential() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let source = MicrosoftAdsSource::new(config(&env).unwrap());
    let f = source.credential_fingerprint(ACCOUNTS[0]);
    assert!(!f.is_empty());
    assert_eq!(f, source.credential_fingerprint(ACCOUNTS[1]));
    assert_no_secret(&f);
    for (var, value) in [
        ("CUBEJS_DB_MICROSOFTADS_REFRESH_TOKEN", "M.C1_other"),
        ("CUBEJS_DB_MICROSOFTADS_DEVELOPER_TOKEN", "msa-other-dev"),
        ("CUBEJS_DB_MICROSOFTADS_CLIENT_ID", "other-client"),
    ] {
        let mut other = env.clone();
        other.insert(var.into(), value.into());
        let source2 = MicrosoftAdsSource::new(config(&other).unwrap());
        assert_ne!(f, source2.credential_fingerprint(ACCOUNTS[0]), "{var}");
    }
}

#[test]
fn microsoftads_debug_hides_secrets() {
    let cache = scratch_dir();
    let config = config(&env_for("http://127.0.0.1:1", &cache)).unwrap();
    assert_no_secret(&format!("{config:?}"));
    assert_no_secret(&format!("{:?}", MicrosoftAdsSource::new(config)));
}

#[tokio::test]
async fn the_factory_builds_microsoftads() {
    let cache = scratch_dir();
    let env = env_for("http://127.0.0.1:1", &cache);
    let driver_config = DriverConfig::from_env_source(&env, None, false).unwrap();
    let driver =
        crate::factory::DriverFactory::create_with_env("microsoftads", driver_config, &env)
            .unwrap();
    assert!(driver.read_only());
    driver.release().await.unwrap();
}

/// The old access token has expired and the token endpoint is down (503,
/// then 429 after its retries): the fetch fails without any refusal, the
/// rows stay visible (views and the files), the check is not forgotten;
/// with the endpoint back, the next refresh renews and fills.
#[tokio::test]
async fn microsoftads_a_token_endpoint_outage_is_no_refusal() {
    for (status, limited) in [(503u16, false), (429, true)] {
        let fake = Fake::new();
        let server = serve(fake.clone()).await;
        let cache = scratch_dir();
        let env = env_for(&server.endpoint, &cache);
        let driver = driver_at(&env, T0);
        driver.refresh_now().await.unwrap();
        let n = "SELECT count(*) FROM microsoftads.campaign_daily";
        assert_eq!(count(&driver, n).await, 3 * 91);
        let file = driver
            .entity_store(ACCOUNTS[0])
            .parquet("campaign_daily");
        let raw = format!("SELECT count(*) FROM read_parquet('{}')", file.display());
        assert_eq!(count(&driver, &raw).await, 2 * 91);

        // An hour later: the access token has expired (Microsoft answers it
        // 109) and the token endpoint is down.
        fake.valid.lock().unwrap().clear();
        *fake.token_down.lock().unwrap() = Some(status);
        fake.phase.store(1, Ordering::SeqCst);
        fake.clear();
        let later = T0 + EXPIRES_IN + 10;
        driver.source().set_now(Some(later));
        let err = driver.refresh_now().await.unwrap_err();
        let text = err.to_string();
        assert!(!driver.source().denies_access(&err), "{text}");
        assert!(text.contains(&format!("({status})")), "{text}");
        assert_eq!(text.contains(crate::api::http::LIMITED_MARK), limited, "{text}");
        assert_no_secret(&text);
        // The expired token is not sent.
        assert!(fake.bearers().is_empty(), "{:?}", fake.bearers());
        // The live check fails the same way, as no refusal; the engine's
        // check is not forgotten.
        let err = driver.source().verify_entity(ACCOUNTS[0]).await.unwrap_err();
        assert!(!driver.source().denies_access(&err), "{err}");
        assert!(err.to_string().contains(&format!("({status})")), "{err}");
        driver.verify_now().await.unwrap();
        // Still visible: this driver, a new one, and the raw files.
        assert_eq!(count(&driver, n).await, 3 * 91);
        assert_eq!(count(&driver, &raw).await, 2 * 91);
        let again = driver_at(&env, later);
        assert_eq!(count(&again, n).await, 3 * 91);
        assert_eq!(count(&again, &raw).await, 2 * 91);

        // Back: renewed with the kept refresh token, filled.
        *fake.token_down.lock().unwrap() = None;
        driver.refresh_now().await.unwrap();
        assert_eq!(fake.refreshes().last().unwrap(), &format!("{ISSUED_RT}1"));
        assert_eq!(
            impressions_on(&driver, "campaign_daily", "campaign_id", "7100011", day(2)).await,
            fake.impressions("7100011", day(2))
        );
        let _ = std::fs::remove_dir_all(&cache);
    }
}

/// A refused renewal while another process kept a fresher access token
/// with the same refresh token (one that does not rotate): that token is
/// used, no error is recorded, and a renewal is not barred for the rest of
/// the refresh, both when it was due and when a call was refused as
/// expired.
#[tokio::test]
async fn microsoftads_a_refused_renewal_takes_a_fresher_kept_access_token() {
    let fake = Fake::new();
    fake.rotate.store(false, Ordering::SeqCst);
    let server = serve(fake.clone()).await;
    let cache = scratch_dir();
    let env = env_for(&server.endpoint, &cache);
    let driver = driver_at(&env, T0);
    probe(&driver).await.unwrap();
    let path = driver.source().microsoftads_config().secrets_dir.join(TOKEN_FILE);
    let (at1, rt, _) = kept(&path);
    assert_eq!(rt, REFRESH);

    // Due: the endpoint refuses this renewal (a transient refusal of the
    // same refresh token) while the other process's token lands.
    let write = |access: &'static str, renew_at: u64| {
        let file = path.clone();
        let record = json!({"access_token": access, "refresh_token": REFRESH, "renew_at": renew_at});
        Box::new(move || std::fs::write(&file, record.to_string()).unwrap())
            as Box<dyn Fn() + Send + Sync>
    };
    let t1 = T0 + RENEW_AFTER;
    fake.refreshable.lock().unwrap().clear();
    fake.valid.lock().unwrap().insert("EwB-other-a".to_string());
    *fake.on_refused.lock().unwrap() = Some(write("EwB-other-a", t1 + 100));
    fake.clear();
    driver.source().set_now(Some(t1));
    probe(&driver).await.unwrap();
    assert_eq!(fake.refreshes(), [REFRESH]);
    assert_eq!(fake.bearers(), ["EwB-other-a"]);
    assert!(driver.source().last_renewal_error().is_none());

    // A call refused as expired: the renewal is refused again, the other
    // process's newer token is taken and the call made again with it.
    fake.valid.lock().unwrap().remove("EwB-other-a");
    fake.valid.lock().unwrap().insert("EwB-other-b".to_string());
    *fake.on_refused.lock().unwrap() = Some(write("EwB-other-b", t1 + 200));
    fake.clear();
    probe(&driver).await.unwrap();
    assert_eq!(fake.bearers(), ["EwB-other-a", "EwB-other-b"]);
    assert!(driver.source().last_renewal_error().is_none());
    let _ = at1;
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn microsoftads_a_fault_without_message_still_names_its_code() {
    let cache = scratch_dir();
    let source = MicrosoftAdsSource::new(config(&env_for("http://127.0.0.1:1", &cache)).unwrap());
    for (body, rendered) in [
        (r#"{"Type":"AdApiFaultDetail","Errors":[{"Code":105}]}"#, "(code 105)"),
        (r#"{"Type":"AdApiFaultDetail","Errors":[{"Code":106,"ErrorCode":"UserIsNotAuthorized"}]}"#, "UserIsNotAuthorized (code 106)"),
        (r#"{"Type":"AdApiFaultDetail","Errors":[{"Code":109,"Message":"expired"}]}"#, "expired (code 109)"),
    ] {
        let message = microsoftads_message(body);
        assert_eq!(message, rendered);
        let err = DriverError::Connection {
            pool_name: "microsoftads".into(),
            message: format!("Microsoft Advertising (400): {message}"),
        };
        assert!(source.denies_access(&err), "{message}");
    }
}
