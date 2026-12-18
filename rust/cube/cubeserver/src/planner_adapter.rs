//! [`QueryService`] backed by the `cubeplanner` crate: `/v1/sql` and
//! `/v1/dry-run` plan SQL from the YAML data model with no JavaScript.
//!
//! `/v1/load` still needs the query orchestrator (queue, cache and
//! pre-aggregations), so it keeps answering 501 here.
//!
//! The planner's model is built on `Rc` (it mirrors the `cube_bridge` traits,
//! which are single threaded), so it is neither `Send` nor `Sync` and cannot
//! be shared by an async server. [`PlannerPool`] keeps each model on its own
//! OS thread and talks to those threads over channels, which confines the
//! `Rc`s to one thread and still plans several requests in parallel.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;

use async_trait::async_trait;
use axum::http::StatusCode;
use cubeplanner::{plan, Dialect, Model, PlanOptions, PlannerError, PlannerQuery};
use cubequery::types::QueryType;
use serde_json::{json, Map, Value};
use tokio::sync::oneshot;

use crate::error::ApiError;
use crate::rbac::dependencies::MemberGraph;
use crate::services::{NormalizedRequest, QueryService, RequestContext};

/// The planned statement of one query, in a form that can cross threads.
#[derive(Debug, Clone)]
pub struct PlannedQuery {
    pub sql: String,
    pub params: Vec<Option<String>>,
    /// `{ member: "asc" | "desc" }`, as the REST response spells it.
    pub order: Map<String, Value>,
}

impl PlannedQuery {
    /// The `sql` member of the `/v1/sql` response.
    ///
    /// The Node.js gateway also returns orchestrator-derived fields
    /// (`preAggregations`, `cacheKeyQueries`, `aliasNameToMember`,
    /// `canUseTransformedQuery`, `external`, `dataSource`); they do not exist
    /// until the orchestrator is ported.
    pub fn to_json(&self) -> Value {
        json!({
            "sql": [self.sql, self.params],
            "order": Value::Object(self.order.clone()),
        })
    }
}

/// A planning failure in a form that can cross a thread boundary
/// (`PlannerError` carries a `CubeError`, which is not `Send`).
#[derive(Debug, Clone)]
pub struct PlanFailure {
    /// The request caused it, so the client gets a 4xx.
    pub user_error: bool,
    pub message: String,
}

impl PlanFailure {
    fn from_planner(err: PlannerError) -> Self {
        Self {
            user_error: err.is_user_error(),
            message: err.message(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            user_error: false,
            message: message.into(),
        }
    }
}

/// A planned statement: the SQL, its bound parameters, and the map that turns
/// result-set column names back into member names.
#[derive(Debug, Clone)]
pub struct PlannedStatement {
    pub sql: String,
    pub params: Vec<Option<String>>,
    /// `orders__status` → `orders.status` (`BaseQuery.aliasNameToMember`).
    pub alias_name_to_member: std::collections::HashMap<String, String>,
    /// The data source the query's cubes declare, `None` when they declare
    /// none and the query runs on the caller's default one.
    pub data_source: Option<String>,
    /// Every cube the plan reads ([`cubeplanner::PlannedSql::cubes`]).
    pub cubes: Vec<String>,
}

struct Job {
    query: PlannerQuery,
    /// Every member and cube name the query mentions, to find its data source.
    members: Vec<String>,
    security_context: Value,
    reply: oneshot::Sender<Result<PlannedStatement, PlanFailure>>,
}

/// A fixed set of worker threads, each owning its own compiled [`Model`].
pub struct PlannerPool {
    jobs: Sender<Job>,
    workers: usize,
    model_path: PathBuf,
    /// The data source of every cube and member, shared by the workers: the
    /// one snapshot that decides where a query runs, and what the RBAC
    /// checks read ([`Self::data_sources`]).
    data_sources: Arc<DataSources>,
}

impl std::fmt::Debug for PlannerPool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlannerPool")
            .field("model_path", &self.model_path)
            .field("workers", &self.workers)
            .finish()
    }
}

impl PlannerPool {
    /// Compiles the model once up front to surface errors at start, then
    /// spawns `workers` threads that each compile their own copy.
    pub fn load(
        model_path: impl AsRef<Path>,
        dialect: Dialect,
        workers: usize,
    ) -> Result<Self, PlannerError> {
        Self::load_with_context(
            model_path,
            dialect,
            workers,
            cubemodel::TemplateContext::default(),
        )
    }

    /// As [`Self::load`], with the `COMPILE_CONTEXT` the templates see.
    pub fn load_with_context(
        model_path: impl AsRef<Path>,
        dialect: Dialect,
        workers: usize,
        context: cubemodel::TemplateContext,
    ) -> Result<Self, PlannerError> {
        Self::load_with_dialects(model_path, dialect, HashMap::new(), workers, context)
    }

    /// As [`Self::load_with_context`], planning a query whose cubes declare a
    /// `data_source` in that data source's dialect. `dialect` covers the cubes
    /// that declare none.
    pub fn load_with_dialects(
        model_path: impl AsRef<Path>,
        dialect: Dialect,
        by_data_source: HashMap<String, Dialect>,
        workers: usize,
        context: cubemodel::TemplateContext,
    ) -> Result<Self, PlannerError> {
        let model_path = model_path.as_ref().to_path_buf();
        let by_data_source = Arc::new(by_data_source);
        // Fail fast on a broken model instead of inside every worker.
        Model::from_dir_with_context(&model_path, &context)?;
        let data_sources = Arc::new(
            DataSources::load(&model_path, &context)
                .map_err(PlannerError::model)?
                .with_dialects(dialect, &by_data_source),
        );

        let workers = workers.max(1);
        let (jobs, receiver) = mpsc::channel::<Job>();
        let receiver = Arc::new(Mutex::new(receiver));

        for index in 0..workers {
            let receiver = Arc::clone(&receiver);
            let path = model_path.clone();
            let context = context.clone();
            let by_data_source = by_data_source.clone();
            let sources = data_sources.clone();
            thread::Builder::new()
                .name(format!("cube-planner-{index}"))
                .spawn(move || {
                    Self::worker(receiver, path, dialect, by_data_source, context, sources)
                })
                .map_err(|e| {
                    PlannerError::model(format!("Failed to spawn a planner thread: {e}"))
                })?;
        }

        Ok(Self {
            jobs,
            workers,
            model_path,
            data_sources,
        })
    }

    /// The data-source snapshot the workers plan with.
    pub fn data_sources(&self) -> Arc<DataSources> {
        self.data_sources.clone()
    }

    fn worker(
        receiver: Arc<Mutex<Receiver<Job>>>,
        model_path: PathBuf,
        dialect: Dialect,
        by_data_source: Arc<HashMap<String, Dialect>>,
        context: cubemodel::TemplateContext,
        sources: Arc<DataSources>,
    ) {
        let compiled =
            Model::from_dir_with_context(&model_path, &context).map_err(|err| err.message());
        let model = match compiled {
            Ok(model) => model,
            Err(message) => {
                // The model compiled at start-up, so this is unexpected;
                // answer every job with the error rather than exiting quietly.
                loop {
                    let Ok(job) = Self::next_job(&receiver) else {
                        return;
                    };
                    let _ = job.reply.send(Err(PlanFailure::internal(message.clone())));
                }
            }
        };

        while let Ok(job) = Self::next_job(&receiver) {
            let result = sources
                .of_query(&job.members)
                .and_then(|data_source| {
                    let dialect = match &data_source {
                        None => dialect,
                        Some(name) => by_data_source.get(name).copied().ok_or_else(|| {
                            PlanFailure::internal(format!(
                                "The {name} data source is not declared in cube.yml, or its type has no SQL dialect"
                            ))
                        })?,
                    };
                    let options = PlanOptions::default()
                        .with_dialect(dialect)
                        .with_security_context(job.security_context);

                    plan(&model, &job.query, &options)
                        .map(|planned| PlannedStatement {
                            sql: planned.sql.clone(),
                            params: planned.param_strings(),
                            alias_name_to_member: planned.alias_name_to_member.clone(),
                            data_source,
                            cubes: planned.cubes.clone(),
                        })
                        .map_err(PlanFailure::from_planner)
                });

            // A dropped receiver means the request is gone; nothing to do.
            let _ = job.reply.send(result);
        }
    }

    fn next_job(receiver: &Arc<Mutex<Receiver<Job>>>) -> Result<Job, ()> {
        let guard = receiver.lock().map_err(|_| ())?;
        guard.recv().map_err(|_| ())
    }

    /// Plans one query on a worker thread.
    pub async fn plan(
        &self,
        query: PlannerQuery,
        members: Vec<String>,
        security_context: Value,
    ) -> Result<PlannedStatement, PlanFailure> {
        let (reply, response) = oneshot::channel();

        self.jobs
            .send(Job {
                query,
                members,
                security_context,
                reply,
            })
            .map_err(|_| PlanFailure::internal("The planner pool has shut down"))?;

        response
            .await
            .map_err(|_| PlanFailure::internal("The planner worker stopped"))?
    }
}

/// Plans SQL for REST requests from a model directory.
#[derive(Debug)]
pub struct PlannerQueryService {
    pool: PlannerPool,
}

impl PlannerQueryService {
    pub fn load(
        model_path: impl AsRef<Path>,
        dialect: Dialect,
        workers: usize,
    ) -> Result<Self, PlannerError> {
        Ok(Self {
            pool: PlannerPool::load(model_path, dialect, workers)?,
        })
    }

    /// As [`Self::load`], with the `COMPILE_CONTEXT` the model's templates
    /// render with. Each tenant compiles with its own.
    pub fn load_with_context(
        model_path: impl AsRef<Path>,
        dialect: Dialect,
        workers: usize,
        context: cubemodel::TemplateContext,
    ) -> Result<Self, PlannerError> {
        Ok(Self {
            pool: PlannerPool::load_with_context(model_path, dialect, workers, context)?,
        })
    }

    /// As [`Self::load_with_context`], with a dialect per declared data source
    /// (see [`PlannerPool::load_with_dialects`]).
    pub fn load_with_dialects(
        model_path: impl AsRef<Path>,
        dialect: Dialect,
        by_data_source: HashMap<String, Dialect>,
        workers: usize,
        context: cubemodel::TemplateContext,
    ) -> Result<Self, PlannerError> {
        Ok(Self {
            pool: PlannerPool::load_with_dialects(
                model_path,
                dialect,
                by_data_source,
                workers,
                context,
            )?,
        })
    }

    /// The data-source snapshot this planner runs queries with.
    pub fn data_sources(&self) -> Arc<DataSources> {
        self.pool.data_sources()
    }

    /// A planning failure caused by the request is a client error; anything
    /// else is not, like `ApiGateway.handleError`.
    fn api_error(failure: PlanFailure) -> ApiError {
        if failure.user_error {
            ApiError::bad_request(failure.message)
        } else {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, failure.message)
        }
    }

    /// Plans one already-normalized query, for callers that hold the JSON
    /// rather than a `NormalizedRequest` (the orchestrator's compiler).
    pub async fn plan_value(
        &self,
        normalized_query: &Value,
        security_context: &Value,
    ) -> Result<PlannedStatement, PlanFailure> {
        let mut value = normalized_query.clone();
        if let Some(object) = value.as_object_mut() {
            if object.contains_key("limit") {
                object.remove("rowLimit");
            }
        }

        let members = query_members(&value);
        let query = PlannerQuery::from_value(value).map_err(PlanFailure::from_planner)?;
        self.pool
            .plan(query, members, security_context.clone())
            .await
    }

    /// Plans one normalized query of a request.
    async fn plan_statement(
        &self,
        ctx: &RequestContext,
        normalized: &cubequery::types::NormalizedQuery,
    ) -> Result<PlannedStatement, ApiError> {
        // Both shapes are the camelCase JSON of the REST API.
        let mut value = serde_json::to_value(normalized).map_err(|e| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Failed to encode the normalized query: {e}"),
            )
        })?;

        // `remapToQueryAdapterFormat` mirrors `limit` into `rowLimit`, but
        // the planner treats `rowLimit` as an alias of `limit`, so sending
        // both is a duplicate field. They hold the same value here.
        if let Some(object) = value.as_object_mut() {
            if object.contains_key("limit") {
                object.remove("rowLimit");
            }
        }
        let members = query_members(&value);
        let query = PlannerQuery::from_value(value)
            .map_err(|e| Self::api_error(PlanFailure::from_planner(e)))?;

        self.pool
            .plan(query, members, ctx.security_context.clone())
            .await
            .map_err(Self::api_error)
    }

    /// Plans query `index` of `request` and runs the request's
    /// [`NormalizedRequest::join_check`] on that very statement: what is
    /// checked is what runs or is returned.
    pub async fn plan_query(
        &self,
        ctx: &RequestContext,
        request: &NormalizedRequest,
        index: usize,
    ) -> Result<PlannedStatement, ApiError> {
        let normalized = request
            .queries
            .get(index)
            .ok_or_else(|| ApiError::bad_request("Query param is required"))?;
        let statement = self.plan_statement(ctx, normalized).await?;
        if let Some(check) = &request.join_check {
            check.check(index, &statement.cubes)?;
        }
        Ok(statement)
    }

    async fn plan_all(
        &self,
        ctx: &RequestContext,
        request: &NormalizedRequest,
    ) -> Result<Vec<PlannedQuery>, ApiError> {
        let mut planned = Vec::with_capacity(request.queries.len());

        for (index, normalized) in request.queries.iter().enumerate() {
            let statement = self.plan_query(ctx, request, index).await?;

            planned.push(PlannedQuery {
                sql: statement.sql,
                params: statement.params,
                order: normalized
                    .order
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|item| {
                        (
                            item.id,
                            Value::String(if item.desc { "desc" } else { "asc" }.to_string()),
                        )
                    })
                    .collect(),
            });
        }

        Ok(planned)
    }
}

/// Which data source each cube and member of a model reads from, as
/// `CompilerApi.memberToDataSource` answers it.
#[derive(Debug)]
pub struct DataSources {
    /// `cube.member` → data source; a view's member maps to the data source
    /// of the cube it was included from.
    members: HashMap<String, String>,
    /// Cube name → data source, for a query that names a cube but no member.
    cubes: HashMap<String, String>,
    /// What each member reads, for the role restrictions.
    graph: MemberGraph,
    /// Federated cube → the connections it reads (`meta.federatedSources`).
    /// Only cubes whose data source is a federated one are listed.
    federated: HashMap<String, BTreeSet<String>>,
    /// Federated cubes whose source list is missing, empty or not all
    /// strings: they cannot be placed, so access to them is refused.
    unplaceable: BTreeSet<String>,
    /// The cubes read straight from one table (`sql_table`), for the SQL
    /// runner of the connections ([`crate::rbac::sql_runner`]).
    tables: Vec<ModeledTable>,
    /// The dialect each data source is planned in, and the one of those
    /// that declare none.
    dialects: HashMap<String, Dialect>,
    default_dialect: Dialect,
}

/// A cube over one table (`sql_table`, no `sql`), with the SQL of its
/// dimensions and measures as the model writes it.
#[derive(Debug, Clone)]
pub struct ModeledTable {
    pub cube: String,
    pub data_source: String,
    pub sql_table: String,
    /// The cube's own `sql` when it reads `sql_table` through it
    /// (`SELECT * FROM t FINAL`): the rows are read through it, unchanged.
    pub source: Option<String>,
    /// `cube.member` → its `sql`, `None` when it has none (a `count`).
    pub dimensions: Vec<(String, Option<String>)>,
    pub measures: Vec<(String, Option<String>)>,
}

/// The table a cube's `sql` reads whole: `SELECT * FROM <table>`, with
/// ClickHouse's `FINAL` or not, and nothing else (no filter, join or
/// template). The cube's rows are then the table's.
pub fn whole_table_of(sql: &str) -> Option<String> {
    let sql = sql.trim().trim_end_matches(';').trim();
    if sql.contains('{') || sql.contains('$') {
        return None;
    }
    let words: Vec<&str> = sql.split_whitespace().collect();
    let table = match words.as_slice() {
        [select, star, from, table] | [select, star, from, table, _]
            if select.eq_ignore_ascii_case("select")
                && *star == "*"
                && from.eq_ignore_ascii_case("from") =>
        {
            *table
        }
        _ => return None,
    };
    if let [.., last] = words.as_slice() {
        if words.len() == 5 && !last.eq_ignore_ascii_case("final") {
            return None;
        }
    }
    let plain = table
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '`' | '"'));
    (plain && !table.starts_with('.') && !table.ends_with('.')).then(|| table.to_string())
}

impl DataSources {
    pub fn load(model_path: &Path, context: &cubemodel::TemplateContext) -> Result<Self, String> {
        let model = cubemodel::ModelLoader::with_context(context.clone())
            .load_dir_with(model_path)
            .map_err(|e| e.to_string())?;

        let cubes = model
            .cube_list()
            .into_iter()
            .filter(|cube| !cube.is_view)
            .map(|cube| {
                let data_source = cube
                    .data_source
                    .clone()
                    .unwrap_or_else(|| cubesqlbridge::DEFAULT_DATA_SOURCE.to_string());
                (cube.name.clone(), data_source)
            })
            .collect();

        // Only a cube on a federated data source reads other connections:
        // the meta of any other cube never widens what it needs.
        let mut federated = HashMap::new();
        let mut unplaceable = BTreeSet::new();
        for cube in model.cube_list().into_iter().filter(|cube| !cube.is_view) {
            let Some(data_source) = cube.data_source.as_deref() else {
                continue;
            };
            if !is_federated_data_source(data_source) {
                continue;
            }
            let listed = cube
                .meta
                .as_ref()
                .and_then(|meta| meta.get("federatedSources"))
                .and_then(Value::as_array);
            let sources: Option<BTreeSet<String>> = listed.and_then(|listed| {
                listed
                    .iter()
                    .map(|source| source.as_str().map(str::to_string))
                    .collect()
            });
            match sources {
                Some(sources) if !sources.is_empty() => {
                    federated.insert(cube.name.clone(), sources);
                }
                _ => {
                    unplaceable.insert(cube.name.clone());
                }
            }
        }

        let tables = model
            .cube_list()
            .into_iter()
            .filter(|cube| !cube.is_view)
            .filter_map(|cube| {
                let (sql_table, source) = match (&cube.sql, &cube.sql_table) {
                    (None, Some(table)) => (table.clone(), None),
                    (Some(sql), _) => (whole_table_of(sql)?, Some(sql.trim().to_string())),
                    (None, None) => return None,
                };
                let data_source = cube
                    .data_source
                    .clone()
                    .unwrap_or_else(|| cubesqlbridge::DEFAULT_DATA_SOURCE.to_string());
                let named = |name: &String| format!("{}.{name}", cube.name);
                Some(ModeledTable {
                    cube: cube.name.clone(),
                    data_source,
                    sql_table,
                    source,
                    dimensions: cube
                        .dimensions
                        .iter()
                        .map(|(name, d)| (named(name), d.sql.clone()))
                        .collect(),
                    measures: cube
                        .measures
                        .iter()
                        .map(|(name, m)| (named(name), m.sql.clone()))
                        .collect(),
                })
            })
            .collect();

        Ok(Self {
            members: cubesqlbridge::member_to_data_source(&model),
            cubes,
            graph: MemberGraph::build(&model),
            federated,
            unplaceable,
            tables,
            dialects: HashMap::new(),
            default_dialect: Dialect::default(),
        })
    }

    /// The same snapshot with the dialect of each data source.
    pub fn with_dialects(mut self, default: Dialect, by_data_source: &HashMap<String, Dialect>) -> Self {
        self.default_dialect = default;
        self.dialects = by_data_source.clone();
        self
    }

    /// The dialect the model declares for `data_source`, if it does.
    pub fn known_dialect(&self, data_source: &str) -> Option<Dialect> {
        self.dialects.get(data_source).copied()
    }

    /// The dialect `data_source` is planned in.
    pub fn dialect_of(&self, data_source: &str) -> Dialect {
        self.dialects
            .get(data_source)
            .copied()
            .unwrap_or(self.default_dialect)
    }

    /// The cubes read straight from a table of `data_source`. A federated
    /// cube never is: it reads other connections.
    pub fn tables_of(&self, data_source: &str) -> Vec<&ModeledTable> {
        self.tables
            .iter()
            .filter(|table| table.data_source == data_source)
            .filter(|table| !self.federated.contains_key(&table.cube))
            .filter(|table| !self.unplaceable.contains(&table.cube))
            .collect()
    }

    /// The connections a federated cube reads (its `meta.federatedSources`);
    /// `None` for a cube without them, and for a view.
    pub fn federated_sources_of_cube(&self, cube: &str) -> Option<&BTreeSet<String>> {
        self.federated.get(cube)
    }

    /// The cube a member (`cube.member`, optionally with a granularity)
    /// comes from: a view's member answers its source cube.
    pub fn source_cube_of<'a>(&'a self, name: &'a str) -> &'a str {
        let mut path = name.split('.');
        let cube = path.next().unwrap_or(name);
        let Some(member) = path.next() else {
            return cube;
        };
        let member = &name[..cube.len() + 1 + member.len()];
        self.graph
            .source_member(member)
            .and_then(|source| source.split('.').next())
            .unwrap_or(cube)
    }

    /// The connections one member reads: those of its federated cube, else
    /// its data source. `None` when the model cannot place it.
    /// A member of a federated cube without a usable source list is `None`.
    pub fn connections_of(&self, name: &str) -> Option<BTreeSet<String>> {
        let data_source = self.data_source_of(name)?;
        let cube = self.source_cube_of(name);
        if self.unplaceable.contains(cube) {
            return None;
        }
        Some(
            self.federated_sources_of_cube(cube)
                .cloned()
                .unwrap_or_else(|| BTreeSet::from([data_source.to_string()])),
        )
    }

    /// [`Self::data_sources_of_cube`] with each federated cube's data source
    /// replaced by the connections it reads: what access to the cube or
    /// view needs. Empty for a name the model does not know, and for a
    /// cube (or a view over one) that cannot be placed: nothing allows it.
    pub fn connections_of_cube(&self, cube: &str) -> BTreeSet<String> {
        if let Some(data_source) = self.cubes.get(cube) {
            if self.unplaceable.contains(cube) {
                return BTreeSet::new();
            }
            return self
                .federated_sources_of_cube(cube)
                .cloned()
                .unwrap_or_else(|| BTreeSet::from([data_source.clone()]));
        }
        let prefix = format!("{cube}.");
        let mut out = BTreeSet::new();
        for member in self.members.keys().filter(|m| m.starts_with(&prefix)) {
            match self.connections_of(member) {
                Some(reads) => out.extend(reads),
                None => return BTreeSet::new(),
            }
        }
        out
    }

    /// The member dependency graph of the same model.
    pub fn graph(&self) -> &MemberGraph {
        &self.graph
    }

    /// The data source one member (`cube.member`, optionally followed by a
    /// granularity) or cube name reads from; `None` when the model has no
    /// such cube or view member. A view's member answers its source cube's.
    pub fn data_source_of(&self, name: &str) -> Option<&str> {
        let mut path = name.split('.');
        let cube = path.next()?;
        match path.next() {
            Some(member) => self
                .members
                .get(&format!("{cube}.{member}"))
                .or_else(|| self.cubes.get(cube)),
            None => self.cubes.get(cube),
        }
        .map(String::as_str)
    }

    /// Every data source `members` read from, `default` included by name.
    /// Unlike [`Self::of_query`], several are not an error, and a name the
    /// model does not know is left out.
    pub fn data_sources_of(&self, members: &[String]) -> BTreeSet<String> {
        members
            .iter()
            .filter_map(|name| self.data_source_of(name))
            .map(str::to_string)
            .collect()
    }

    /// The data sources of a cube (one) or of a view (those of every member
    /// it includes). Empty for a name the model does not know.
    pub fn data_sources_of_cube(&self, cube: &str) -> BTreeSet<String> {
        if let Some(data_source) = self.cubes.get(cube) {
            return BTreeSet::from([data_source.clone()]);
        }
        let prefix = format!("{cube}.");
        self.members
            .iter()
            .filter(|(member, _)| member.starts_with(&prefix))
            .map(|(_, data_source)| data_source.clone())
            .collect()
    }

    /// The one data source `members` read from, `None` for the default one.
    ///
    /// A query spanning two data sources is refused, as the Node.js
    /// `CompilerApi` does: no single database can run its SQL.
    fn of_query(&self, members: &[String]) -> Result<Option<String>, PlanFailure> {
        let found: BTreeSet<&str> = members
            .iter()
            .filter_map(|name| self.data_source_of(name))
            .collect();

        let mut found = found.into_iter();
        match (found.next(), found.next()) {
            (None, _) => Ok(None),
            (Some(only), None) if only == cubesqlbridge::DEFAULT_DATA_SOURCE => Ok(None),
            (Some(only), None) => Ok(Some(only.to_string())),
            (Some(first), Some(second)) => {
                let rest: Vec<&str> = found.collect();
                let names = std::iter::once(first)
                    .chain(std::iter::once(second))
                    .chain(rest)
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(PlanFailure {
                    user_error: true,
                    message: format!(
                        "The query reads from more than one data source ({names}); a query can only use cubes of one data source"
                    ),
                })
            }
        }
    }
}

/// Whether `data_source` is a federated one: the type the orchestrator
/// declares for it, or its `__federado` name when nothing is declared.
fn is_federated_data_source(data_source: &str) -> bool {
    match crate::orchestrator_adapter::declared_db_type(data_source) {
        Some(db_type) => db_type == crate::rbac::federation::FEDERATED_DB_TYPE,
        None => crate::rbac::federation::is_federated_name(data_source),
    }
}

/// Every member and cube name a normalized query mentions: its measures,
/// dimensions, segments, time dimensions, filters (nested `and`/`or`
/// included), member expressions' cubes and join hints.
fn query_members(query: &Value) -> Vec<String> {
    fn push_str(out: &mut Vec<String>, value: Option<&Value>) {
        if let Some(name) = value.and_then(Value::as_str) {
            out.push(name.to_string());
        }
    }

    fn filters(out: &mut Vec<String>, value: &Value) {
        for filter in value.as_array().into_iter().flatten() {
            push_str(out, filter.get("member"));
            push_str(out, filter.get("dimension"));
            for group in ["and", "or"] {
                if let Some(nested) = filter.get(group) {
                    filters(out, nested);
                }
            }
        }
    }

    let mut out = Vec::new();
    for key in ["measures", "dimensions", "segments"] {
        for member in query
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            match member {
                Value::String(name) => out.push(name.clone()),
                // A member expression names the cube it is evaluated in.
                Value::Object(_) => push_str(&mut out, member.get("cubeName")),
                _ => {}
            }
        }
    }
    for time_dimension in query
        .get("timeDimensions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        push_str(&mut out, time_dimension.get("dimension"));
    }
    if let Some(value) = query.get("filters") {
        filters(&mut out, value);
    }
    for hint in query
        .get("joinHints")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match hint {
            Value::String(cube) => out.push(cube.clone()),
            Value::Array(path) => {
                out.extend(path.iter().filter_map(Value::as_str).map(str::to_string))
            }
            _ => {}
        }
    }
    out
}

#[async_trait]
impl QueryService for PlannerQueryService {
    fn data_sources(&self) -> Option<Arc<DataSources>> {
        Some(self.pool.data_sources())
    }

    /// `sql` and `dry_run` plan through [`Self::plan_query`].
    fn checks_joins(&self) -> bool {
        true
    }

    async fn sql(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        let planned = self.plan_all(ctx, &request).await?;

        // A regular query answers with one object, the others with an array.
        Ok(if request.query_type == QueryType::RegularQuery {
            json!({ "sql": planned[0].to_json() })
        } else {
            Value::Array(
                planned
                    .iter()
                    .map(|p| json!({ "sql": p.to_json() }))
                    .collect(),
            )
        })
    }

    async fn dry_run(
        &self,
        ctx: &RequestContext,
        request: NormalizedRequest,
    ) -> Result<Value, ApiError> {
        let planned = self.plan_all(ctx, &request).await?;

        Ok(json!({
            "queryType": request.query_type.as_str(),
            "normalizedQueries": request.queries,
            "queryOrder": planned
                .iter()
                .map(|p| Value::Object(p.order.clone()))
                .collect::<Vec<_>>(),
            "pivotQuery": request.pivot_query,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODEL: &str = r#"
cubes:
  - name: orders
    sql_table: public.orders
    dimensions:
      - name: status
        sql: status
        type: string
    measures:
      - name: count
        type: count

  - name: events
    data_source: warehouse
    sql_table: events
    dimensions:
      - name: kind
        sql: kind
        type: string
      - name: ts
        sql: ts
        type: time
    measures:
      - name: count
        type: count

views:
  - name: activity
    cubes:
      - join_path: events
        includes: [kind, count]
"#;

    fn sources() -> DataSources {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("model.yml"), MODEL).unwrap();
        DataSources::load(dir.path(), &cubemodel::TemplateContext::default()).unwrap()
    }

    fn of(query: Value) -> Result<Option<String>, PlanFailure> {
        sources().of_query(&query_members(&query))
    }

    #[test]
    fn the_snapshot_carries_the_member_graph_of_its_model() {
        let sources = sources();
        assert_eq!(
            sources.graph().source_member("activity.kind"),
            Some("events.kind")
        );
    }

    #[test]
    fn a_cube_without_a_data_source_runs_on_the_default_one() {
        let query = json!({ "measures": ["orders.count"], "dimensions": ["orders.status"] });
        assert_eq!(of(query).unwrap(), None);
    }

    #[test]
    fn a_cube_that_declares_one_runs_there() {
        let query = json!({
            "measures": ["events.count"],
            "timeDimensions": [{ "dimension": "events.ts", "granularity": "day" }],
        });
        assert_eq!(of(query).unwrap().as_deref(), Some("warehouse"));
    }

    #[test]
    fn a_view_member_runs_where_its_cube_does() {
        let query = json!({ "measures": ["activity.count"], "dimensions": ["activity.kind"] });
        assert_eq!(of(query).unwrap().as_deref(), Some("warehouse"));
    }

    #[test]
    fn data_sources_of_names_every_source_and_the_default_one() {
        let sources = sources();
        let members = query_members(&json!({
            "measures": ["orders.count"],
            "filters": [{ "or": [{ "member": "activity.kind", "operator": "set" }] }],
        }));
        assert_eq!(
            sources.data_sources_of(&members),
            BTreeSet::from(["default".to_string(), "warehouse".to_string()])
        );
        assert_eq!(sources.data_source_of("nowhere.count"), None);
        assert_eq!(sources.data_source_of("activity"), None);
    }

    #[test]
    fn a_view_spans_the_sources_of_its_members() {
        let sources = sources();
        assert_eq!(
            sources.data_sources_of_cube("activity"),
            BTreeSet::from(["warehouse".to_string()])
        );
        assert_eq!(
            sources.data_sources_of_cube("orders"),
            BTreeSet::from(["default".to_string()])
        );
        assert!(sources.data_sources_of_cube("nowhere").is_empty());
    }

    #[test]
    fn a_federated_cube_lists_the_connections_it_reads() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("model.yml"),
            r#"
cubes:
  - name: deals
    data_source: bossa__federado
    sql_table: deals
    meta:
      federatedSources: [bossa_sfdb, bossa]
    measures:
      - name: count
        type: count
  - name: orders
    data_source: bossa
    sql_table: orders
    meta:
      owner: sales
    measures:
      - name: count
        type: count
views:
  - name: pipeline
    cubes:
      - join_path: deals
        includes: [count]
"#,
        )
        .unwrap();
        let sources =
            DataSources::load(dir.path(), &cubemodel::TemplateContext::default()).unwrap();
        let both = BTreeSet::from(["bossa".to_string(), "bossa_sfdb".to_string()]);
        assert_eq!(sources.federated_sources_of_cube("deals"), Some(&both));
        assert_eq!(sources.federated_sources_of_cube("orders"), None);
        assert_eq!(sources.federated_sources_of_cube("pipeline"), None);
        assert_eq!(sources.connections_of_cube("deals"), both);
        assert_eq!(sources.connections_of_cube("pipeline"), both);
        assert_eq!(
            sources.connections_of_cube("orders"),
            BTreeSet::from(["bossa".to_string()])
        );
        assert!(sources.connections_of_cube("nowhere").is_empty());
        // The raw data source stays the federated one: that is where it plans.
        assert_eq!(
            sources.data_source_of("deals.count"),
            Some("bossa__federado")
        );
    }

    /// The statement `sql` and `dry_run` return is the one the request's
    /// join check runs on.
    #[tokio::test]
    async fn the_join_check_runs_on_the_statement_returned() {
        use crate::rbac::dependencies::MemberGraph;
        use crate::rbac::restrictions::{
            Effective, JoinCheck, Restrictions, RowFilter, RowOperator,
        };

        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("model.yml"),
            r#"
cubes:
  - name: orders
    sql_table: orders
    joins:
      - name: buyers
        sql: "{CUBE}.buyer_id = {buyers}.id"
        relationship: many_to_one
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: status
        sql: status
        type: string
  - name: buyers
    sql_table: buyers
    dimensions:
      - name: id
        sql: id
        type: number
        primary_key: true
      - name: region
        sql: region
        type: string
"#,
        )
        .unwrap();
        let service = PlannerQueryService::load(dir.path(), Dialect::Postgres, 1).unwrap();
        let graph = MemberGraph::default();
        let effective = Effective::combine(
            [&Restrictions {
                row_filters: vec![RowFilter {
                    member: "buyers.region".into(),
                    operator: RowOperator::Equals,
                    attribute: None,
                    values: Some(vec!["Sul".into()]),
                }],
                blocked_members: vec![],
            }],
            Default::default(),
        );
        let request = |dimensions: Value, covered: &[&str]| {
            let (query_type, queries) = cubequery::get_normalized_queries(
                &json!({ "dimensions": dimensions }),
                false,
                None,
                &cubequery::QueryConfig::default(),
            )
            .unwrap();
            let pivot_query = cubequery::get_pivot_query(query_type, &queries).unwrap();
            NormalizedRequest {
                query_type,
                queries,
                pivot_query,
                join_check: Some(JoinCheck::new(
                    &effective,
                    &graph,
                    vec![covered.iter().map(|c| c.to_string()).collect()],
                )),
            }
        };
        let ctx = RequestContext::default();
        let joins = json!(["orders.status", "buyers.region"]);

        let err = service
            .sql(&ctx, request(joins.clone(), &[]))
            .await
            .unwrap_err();
        assert_eq!(err.status, StatusCode::FORBIDDEN);
        assert_eq!(
            err.body.error,
            "Permission denied: your row filter on buyers could not be applied to this query"
        );
        let err = service
            .dry_run(&ctx, request(joins.clone(), &[]))
            .await
            .unwrap_err();
        assert_eq!(err.status, StatusCode::FORBIDDEN);
        // Covered, or not joined at all, it plans.
        assert!(service.sql(&ctx, request(joins, &["buyers"])).await.is_ok());
        assert!(service
            .sql(&ctx, request(json!(["orders.status"]), &[]))
            .await
            .is_ok());
    }

    #[test]
    fn nested_filters_count() {
        let query = json!({
            "measures": ["orders.count"],
            "filters": [{ "or": [{ "member": "events.kind", "operator": "set" }] }],
        });
        let failure = of(query).unwrap_err();
        assert!(failure.user_error);
        assert!(
            failure.message.contains("default, warehouse"),
            "{}",
            failure.message
        );
    }
}
