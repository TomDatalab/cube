# Salesforce connector — design (short)

## Intent
Read Salesforce objects (Account, Contact, Opportunity…) as tables, so models, the Explorer and
dashboards use them like any database, in the same way the NetSuite and Oracle ERP connectors do.

## Goals / non-goals
- Goal: `CUBEJS_DB_TYPE=salesforce`, each listed object a table of the `salesforce` schema,
  refreshed every N minutes; a form in the Playground's connection screen with the Salesforce logo.
- Non-goal: writing to Salesforce (the connector is read-only; it is not a Forms target).
- Non-goal: username/password/security-token login (decided: Client Credentials only).

## Approaches
1. **Files engine, like NetSuite (picked):** a `Remote` that downloads each object as NDJSON into
   the cache; the embedded DuckDB answers SQL. Reuses caching, refresh, schema listing.
2. Live SOQL translation per query: SOQL lacks joins/aggregations parity; far larger work.
3. Bulk API 2.0 jobs: better for millions of rows but asynchronous (create job, poll, CSV);
   overkill for the 100k-row default. Can come later.

## Design
- Variables:
  - `CUBEJS_DB_SALESFORCE_URL` — the org's My Domain URL (`https://acme.my.salesforce.com`), required.
  - `CUBEJS_DB_SALESFORCE_CLIENT_ID` / `_CLIENT_SECRET` — the Connected App's consumer key and secret, required.
  - `CUBEJS_DB_SALESFORCE_OBJECTS` — comma-separated API names (`Account,Contact,Custom__c`), required.
  - `CUBEJS_DB_SALESFORCE_MAX_ROWS` (100000), `CUBEJS_DB_SALESFORCE_REFRESH_MINUTES` (60),
    `CUBEJS_DB_SALESFORCE_API_VERSION` (`v62.0`).
- Login: OAuth 2.0 Client Credentials — `POST {url}/services/oauth2/token`
  (`grant_type=client_credentials`, client id and secret as form fields) → `access_token`,
  `instance_url`; the token is kept for the remote's life and fetched again after a 401.
- Fields: `GET {instance}/services/data/{ver}/sobjects/{Object}/describe` → every field whose type
  is not `address` or `location` (compound; their parts are fields of their own).
- Rows: `GET …/query?q=SELECT f1,f2 FROM Object` then `nextRecordsUrl` until `done`, capped at
  max rows (`LIMIT` in the SOQL); `attributes` left out (`flat_row`).
- Errors: Salesforce's `[{"message","errorCode"}]` or `error_description` in the message;
  object names validated (letters, digits, `_`).
- Identity (cache directory): URL, objects, hash of the credentials.
- Feature `erp`, factory wiring, NEEDS_ENV, Playground form + logo, docs line in the module header.
- Tests: config validation; mock server covering token, describe, two pages, a 401 retry.
