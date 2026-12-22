//! Postgres (`cube_app`) storage for users, organizations, workspaces,
//! connections and objects. Roles and grants live in SpiceDB, not here.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use deadpool_postgres::{Manager, ManagerConfig, Object, Pool, RecyclingMethod};
use tokio_postgres::error::SqlState;
use tokio_postgres::{NoTls, Row};
use uuid::Uuid;

use super::restrictions::{Attributes, Restrictions};

const MIGRATIONS: &str = include_str!("migrations.sql");

#[derive(Debug)]
pub enum StoreError {
    Conflict(String),
    /// A value the store refuses, with a message for the caller.
    Invalid(String),
    NotFound,
    Db(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(m) => write!(f, "conflict: {m}"),
            Self::Invalid(m) => write!(f, "{m}"),
            Self::NotFound => write!(f, "not found"),
            Self::Db(m) => write!(f, "database error: {m}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<tokio_postgres::Error> for StoreError {
    fn from(e: tokio_postgres::Error) -> Self {
        match e.code() {
            Some(c) if *c == SqlState::UNIQUE_VIOLATION => Self::Conflict(
                e.as_db_error()
                    .and_then(|d| d.constraint())
                    .unwrap_or("unique violation")
                    .to_string(),
            ),
            _ => Self::Db(e.to_string()),
        }
    }
}

impl From<deadpool_postgres::PoolError> for StoreError {
    fn from(e: deadpool_postgres::PoolError) -> Self {
        Self::Db(e.to_string())
    }
}

#[derive(Debug, Clone)]
pub struct NewUser {
    /// The id is generated (a UUID); the username is the login name.
    pub username: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub password_hash: String,
}

#[derive(Debug, Clone)]
pub struct User {
    /// The UUID, lower-case hyphenated.
    pub id: String,
    /// Unique, renamable; never shaped like a UUID.
    pub username: String,
    pub name: Option<String>,
    pub email: Option<String>,
    pub password_hash: String,
    pub disabled: bool,
    pub created_at: DateTime<Utc>,
    pub password_changed_at: DateTime<Utc>,
    /// When the username last changed; `None` if it never did. A token that
    /// names the user by username (`sub`, legacy) issued before it is void.
    pub username_changed_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct Organization {
    pub id: Uuid,
    pub name: String,
    /// Fixed short identifier (the model folder name); never changes.
    pub slug: String,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
}

#[derive(Debug, Clone)]
pub struct Workspace {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
}

/// Substring search plus paging. `limit: None` means no limit.
#[derive(Debug, Clone, Default)]
pub struct Search {
    pub q: Option<String>,
    pub limit: Option<i64>,
    pub offset: i64,
}

impl Search {
    /// The term with `\`, `%` and `_` escaped so `LIKE ... ESCAPE '\'` reads
    /// them literally.
    fn escaped(&self) -> Option<String> {
        self.q.as_deref().map(|q| {
            let mut out = String::with_capacity(q.len());
            for ch in q.chars() {
                if matches!(ch, '\\' | '%' | '_') {
                    out.push('\\');
                }
                out.push(ch);
            }
            out
        })
    }

    fn limit(&self) -> Option<i64> {
        self.limit.map(|l| l.max(0))
    }

    fn offset(&self) -> i64 {
        self.offset.max(0)
    }
}

#[derive(Debug, Clone)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
}

/// A role an organization defines: the workspace permissions it grants.
#[derive(Debug, Clone)]
pub struct Role {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub name: String,
    pub permissions: Vec<String>,
    pub restrictions: Restrictions,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    /// The key (`owner`, `editor`, `viewer`) of a default role of the
    /// organization, `None` for any other role. It survives a rename.
    pub builtin: Option<String>,
}

/// The default roles every organization holds: key and permissions.
pub const DEFAULT_ROLES: [(&str, &[&str]); 3] = [
    (
        "owner",
        &[
            "view",
            "query",
            "read_objects",
            "write_objects",
            "write_data",
            "read_files",
            "write_files",
            "execute",
            "manage",
        ],
    ),
    (
        "editor",
        &["view", "query", "read_objects", "write_objects", "write_data", "read_files", "write_files"],
    ),
    ("viewer", &["view", "query", "read_objects", "read_files"]),
];

/// A role with the number of rules that use it.
#[derive(Debug, Clone)]
pub struct RoleListing {
    pub role: Role,
    pub rules: i64,
}

/// A group of users of an organization. Who is in it, and the rules it is
/// placed in, are SpiceDB relationships.
#[derive(Debug, Clone)]
pub struct Group {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
}

/// A model: a canvas of tables and cubes, each cube built into its own
/// Cube YAML file.
#[derive(Debug, Clone)]
pub struct CubeModel {
    pub id: Uuid,
    pub organization_id: Uuid,
    pub name: String,
    pub definition: serde_json::Value,
    /// The name of the cube a definition without cubes converts to.
    pub cube_name: Option<String>,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: String,
    pub updated_by: String,
}

/// A group with the name of its organization.
#[derive(Debug, Clone)]
pub struct GroupListing {
    pub group: Group,
    pub organization_name: String,
}

/// A named role in a workspace: its members hold a built-in `role`
/// (`owner`, `editor`, `viewer`) or the organization's `role_id` there,
/// exactly one of them. `type` is a free label.
#[derive(Debug, Clone)]
pub struct Rule {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub description: String,
    pub r#type: String,
    pub role: Option<String>,
    pub role_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    /// The folder of the workspace the rule is scoped to, `None` for the
    /// whole workspace.
    pub folder_id: Option<Uuid>,
}

/// What a rule grants: one of its organization's roles. `Builtin` is a row
/// not yet moved to its organization's default role by
/// [`crate::rbac::default_roles`]: it is still read and removed, but the API
/// never writes one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleRole<'a> {
    Builtin(&'a str),
    Custom(Uuid),
}

impl<'a> RuleRole<'a> {
    fn columns(self) -> (Option<&'a str>, Option<Uuid>) {
        match self {
            Self::Builtin(r) => (Some(r), None),
            Self::Custom(id) => (None, Some(id)),
        }
    }
}

impl Rule {
    pub fn role_ref(&self) -> RuleRole<'_> {
        match (&self.role, self.role_id) {
            (_, Some(id)) => RuleRole::Custom(id),
            (Some(r), None) => RuleRole::Builtin(r),
            // The table's check rules this out.
            (None, None) => RuleRole::Builtin("viewer"),
        }
    }
}

/// A rule with the workspace and organization it belongs to.
#[derive(Debug, Clone)]
pub struct RuleListing {
    pub rule: Rule,
    pub workspace_name: String,
    pub organization_id: Uuid,
    pub organization_name: String,
    /// Its role of the organization, if it has one (a rule not yet moved
    /// off a built-in role has none).
    pub role: Option<RuleRoleRow>,
    /// The name of its folder, for a rule scoped to one.
    pub folder_name: Option<String>,
}

/// What a rule's answer shows of its role.
#[derive(Debug, Clone)]
pub struct RuleRoleRow {
    pub name: String,
    pub permissions: Vec<String>,
    /// The key of a default role, `None` for any other.
    pub builtin: Option<String>,
}

impl From<Role> for RuleRoleRow {
    fn from(role: Role) -> Self {
        Self {
            name: role.name,
            permissions: role.permissions,
            builtin: role.builtin,
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceListing {
    pub workspace: Workspace,
    pub organization_name: String,
}

/// How a connection came to its organization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionOrigin {
    /// Created by the organization (`POST /v1/organizations/{id}/connections`):
    /// its owners may edit and delete it.
    Created,
    /// A `cube.yml` data source a platform admin assigned to the organization
    /// (`PUT /v1/connections/{name}/organization`): only platform admins may
    /// edit or delete it.
    Assigned,
}

impl ConnectionOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            ConnectionOrigin::Created => "created",
            ConnectionOrigin::Assigned => "assigned",
        }
    }

    /// Anything but `created` is `assigned`: the stricter reading.
    fn parse(s: &str) -> Self {
        if s == "created" {
            ConnectionOrigin::Created
        } else {
            ConnectionOrigin::Assigned
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionRow {
    pub name: String,
    pub organization_id: Uuid,
    pub origin: ConnectionOrigin,
}

const CONNECTION_COLS: &str = "name, organization_id, origin";

/// A data source's settings as RBAC keeps them: the plain `CUBEJS_DB_*`
/// variables (without `CUBEJS_DB_TYPE`, which is `db_type`) and the secret
/// ones sealed (see [`super::secrets`]).
#[derive(Debug, Clone)]
pub struct DataSourceRow {
    pub id: Uuid,
    pub name: String,
    pub db_type: String,
    pub settings: BTreeMap<String, String>,
    pub secrets: Option<Vec<u8>>,
    /// Why `settings` could not be read (they are empty then).
    pub damaged: Option<String>,
}

const DATA_SOURCE_COLS: &str = "id, name, db_type, settings, secrets";

fn data_source_from(r: &Row) -> DataSourceRow {
    let settings: serde_json::Value = r.get(3);
    let (settings, damaged) = match serde_json::from_value(settings) {
        Ok(settings) => (settings, None),
        Err(e) => (BTreeMap::new(), Some(format!("its settings cannot be read: {e}"))),
    };
    DataSourceRow {
        id: r.get(0),
        name: r.get(1),
        db_type: r.get(2),
        settings,
        secrets: r.get(4),
        damaged,
    }
}

fn connection_from(r: &Row) -> ConnectionRow {
    ConnectionRow {
        name: r.get(0),
        organization_id: r.get(1),
        origin: ConnectionOrigin::parse(r.get(2)),
    }
}

#[derive(Debug, Clone)]
pub struct NewObject {
    pub workspace_id: Uuid,
    /// The folder it goes in, `None` for the workspace's root.
    pub folder_id: Option<Uuid>,
    pub r#type: String,
    pub name: String,
    pub content_type: String,
    pub content: Vec<u8>,
    pub created_by: String,
}

#[derive(Debug, Clone)]
pub struct StoredObject {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub r#type: String,
    pub name: String,
    pub content_type: String,
    pub content: Vec<u8>,
    pub version: i32,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    pub updated_at: DateTime<Utc>,
    pub updated_by: String,
    /// Its folder, `None` at the workspace's root.
    pub folder_id: Option<Uuid>,
}

/// A folder of a workspace's objects; `parent_id` is `None` at the root.
#[derive(Debug, Clone)]
pub struct Folder {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub name: String,
    pub restricted: bool,
    pub created_at: DateTime<Utc>,
    pub created_by: String,
    /// The type of the objects it holds (`dashboard`, `form`, ...).
    pub kind: String,
}

const USER_COLS: &str = "id, name, email, password_hash, disabled, created_at, \
                         password_changed_at, username, username_changed_at";
const OBJECT_COLS: &str = "id, workspace_id, type, name, content_type, content, version, \
                           created_at, created_by, updated_at, updated_by, folder_id";
const FOLDER_COLS: &str =
    "id, workspace_id, parent_id, name, restricted, created_at, created_by, kind";

fn user_from(r: &Row) -> User {
    User {
        id: r.get(0),
        name: r.get(1),
        email: r.get(2),
        password_hash: r.get(3),
        disabled: r.get(4),
        created_at: r.get(5),
        password_changed_at: r.get(6),
        username: r.get(7),
        username_changed_at: r.get(8),
    }
}

/// Whether `s` is a user id: a UUID in its canonical text form only (36
/// characters, lower-case hex, hyphenated), exactly what the `users_uuid`
/// migration treats as one. The one test for "is this a UUID or a
/// username" everywhere (store, identity, SpiceDB subjects, token `sub`).
pub fn is_uuid(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

/// A username shaped like a user id could be taken for another user's id.
fn check_username(username: &str) -> Result<(), StoreError> {
    if is_uuid(username) {
        return Err(StoreError::Invalid("A username cannot be a UUID".into()));
    }
    Ok(())
}

fn org_from(r: &Row) -> Organization {
    Organization {
        id: r.get(0),
        name: r.get(1),
        slug: r.get(2),
        created_at: r.get(3),
        created_by: r.get(4),
    }
}

fn workspace_from(r: &Row) -> Workspace {
    Workspace {
        id: r.get(0),
        organization_id: r.get(1),
        name: r.get(2),
        created_at: r.get(3),
        created_by: r.get(4),
    }
}

const RULE_COLS: &str =
    "id, workspace_id, description, type, role, role_id, created_at, created_by, folder_id";
const ROLE_COLS: &str =
    "id, organization_id, name, permissions, restrictions, created_at, created_by, builtin";
const GROUP_COLS: &str = "id, organization_id, name, created_at, created_by";

fn group_from(r: &Row) -> Group {
    Group {
        id: r.get(0),
        organization_id: r.get(1),
        name: r.get(2),
        created_at: r.get(3),
        created_by: r.get(4),
    }
}

const CUBE_MODEL_COLS: &str = "id, organization_id, name, definition, cube_name, \
     version, created_at, updated_at, created_by, updated_by";

/// Who holds a model's edit lock, and the token that proves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelLock {
    pub user_name: String,
    pub token: String,
}

/// What the last build of a model wrote for one of its cubes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltRecord {
    pub cube_id: String,
    pub cube_name: String,
    pub file_id: Uuid,
    pub built_hash: String,
}

fn built_record_from(r: &Row) -> BuiltRecord {
    BuiltRecord {
        cube_id: r.get(0),
        cube_name: r.get(1),
        file_id: r.get(2),
        built_hash: r.get(3),
    }
}

fn cube_model_from(r: &Row) -> CubeModel {
    CubeModel {
        id: r.get(0),
        organization_id: r.get(1),
        name: r.get(2),
        definition: r.get(3),
        cube_name: r.get(4),
        version: r.get(5),
        created_at: r.get(6),
        updated_at: r.get(7),
        created_by: r.get(8),
        updated_by: r.get(9),
    }
}

fn rule_from(r: &Row) -> Rule {
    Rule {
        id: r.get(0),
        workspace_id: r.get(1),
        description: r.get(2),
        r#type: r.get(3),
        role: r.get(4),
        role_id: r.get(5),
        created_at: r.get(6),
        created_by: r.get(7),
        folder_id: r.get(8),
    }
}

fn folder_from(r: &Row) -> Folder {
    Folder {
        id: r.get(0),
        workspace_id: r.get(1),
        parent_id: r.get(2),
        name: r.get(3),
        restricted: r.get(4),
        created_at: r.get(5),
        created_by: r.get(6),
        kind: r.get(7),
    }
}

/// The role's name, permissions and key at columns `at` to `at + 2`, `None`
/// when the rule has no role row.
fn rule_role_row(r: &Row, at: usize) -> Option<RuleRoleRow> {
    let name: Option<String> = r.get(at);
    let permissions: Option<Vec<String>> = r.get(at + 1);
    name.zip(permissions).map(|(name, permissions)| RuleRoleRow {
        name,
        permissions,
        builtin: r.get(at + 2),
    })
}

/// A stored `restrictions` that does not parse is an error, never "no
/// restriction".
fn role_from(r: &Row) -> Result<Role, StoreError> {
    let restrictions: serde_json::Value = r.get(4);
    let restrictions = serde_json::from_value(restrictions)
        .map_err(|e| StoreError::Db(format!("invalid role restrictions: {e}")))?;
    Ok(Role {
        id: r.get(0),
        organization_id: r.get(1),
        name: r.get(2),
        permissions: r.get(3),
        restrictions,
        created_at: r.get(5),
        created_by: r.get(6),
        builtin: r.get(7),
    })
}

fn restrictions_json(restrictions: &Restrictions) -> Result<serde_json::Value, StoreError> {
    serde_json::to_value(restrictions)
        .map_err(|e| StoreError::Db(format!("invalid role restrictions: {e}")))
}

fn object_from(r: &Row) -> StoredObject {
    StoredObject {
        id: r.get(0),
        workspace_id: r.get(1),
        r#type: r.get(2),
        name: r.get(3),
        content_type: r.get(4),
        content: r.get(5),
        version: r.get(6),
        created_at: r.get(7),
        created_by: r.get(8),
        updated_at: r.get(9),
        updated_by: r.get(10),
        folder_id: r.get(11),
    }
}

/// The queries, shared by [`Store`] (pooled connection) and [`StoreTx`].
mod q {
    use super::*;

    pub async fn create_user(c: &tokio_postgres::Client, u: &NewUser) -> Result<User, StoreError> {
        check_username(&u.username)?;
        let sql = format!(
            "INSERT INTO users (id, username, name, email, password_hash) \
             VALUES ($1, $2, $3, $4, $5) RETURNING {USER_COLS}"
        );
        let id = Uuid::new_v4().hyphenated().to_string();
        let row = c
            .query_one(
                &sql,
                &[&id, &u.username, &u.name, &u.email, &u.password_hash],
            )
            .await?;
        Ok(user_from(&row))
    }

    pub async fn create_organization(
        c: &tokio_postgres::Client,
        name: &str,
        slug: &str,
        created_by: &str,
    ) -> Result<Organization, StoreError> {
        let row = c
            .query_one(
                "INSERT INTO organizations (id, name, slug, created_by) VALUES ($1, $2, $3, $4) \
                 RETURNING id, name, slug, created_at, created_by",
                &[&Uuid::new_v4(), &name, &slug, &created_by],
            )
            .await?;
        Ok(org_from(&row))
    }

    pub async fn create_workspace(
        c: &tokio_postgres::Client,
        organization_id: Uuid,
        name: &str,
        created_by: &str,
    ) -> Result<Workspace, StoreError> {
        let row = c
            .query_one(
                "INSERT INTO workspaces (id, organization_id, name, created_by) \
                 VALUES ($1, $2, $3, $4) \
                 RETURNING id, organization_id, name, created_at, created_by",
                &[&Uuid::new_v4(), &organization_id, &name, &created_by],
            )
            .await?;
        Ok(workspace_from(&row))
    }

    pub async fn create_connection(
        c: &tokio_postgres::Client,
        name: &str,
        organization_id: Uuid,
        origin: ConnectionOrigin,
    ) -> Result<ConnectionRow, StoreError> {
        c.execute(
            "INSERT INTO connections (name, organization_id, origin) VALUES ($1, $2, $3)",
            &[&name, &organization_id, &origin.as_str()],
        )
        .await?;
        Ok(ConnectionRow {
            name: name.to_string(),
            organization_id,
            origin,
        })
    }

    pub async fn delete_organization(
        c: &tokio_postgres::Client,
        id: Uuid,
    ) -> Result<bool, StoreError> {
        match c
            .execute("DELETE FROM organizations WHERE id = $1", &[&id])
            .await
        {
            Ok(n) => Ok(n > 0),
            Err(e) if e.code() == Some(&SqlState::FOREIGN_KEY_VIOLATION) => Err(
                StoreError::Conflict("organization still has workspaces, connections or model files".into()),
            ),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn delete_workspace(
        c: &tokio_postgres::Client,
        id: Uuid,
    ) -> Result<bool, StoreError> {
        Ok(c.execute("DELETE FROM workspaces WHERE id = $1", &[&id])
            .await?
            > 0)
    }

    /// Hands the connection from `from` to `to`; it is then `assigned` (the
    /// new organization did not create it). `true` when a row changed:
    /// `false` when there is none, or it no longer belongs to `from` (a
    /// concurrent move or delete got there first).
    pub async fn move_connection(
        c: &tokio_postgres::Client,
        name: &str,
        from: Uuid,
        to: Uuid,
    ) -> Result<bool, StoreError> {
        Ok(c
            .execute(
                "UPDATE connections SET organization_id = $3, origin = 'assigned' \
                 WHERE name = $1 AND organization_id = $2",
                &[&name, &from, &to],
            )
            .await?
            > 0)
    }

    /// Adds data source `name`, or replaces its settings keeping its id.
    pub async fn put_data_source(
        c: &tokio_postgres::Client,
        name: &str,
        db_type: &str,
        settings: &BTreeMap<String, String>,
        secrets: Option<&[u8]>,
    ) -> Result<Uuid, StoreError> {
        let settings =
            serde_json::to_value(settings).map_err(|e| StoreError::Db(e.to_string()))?;
        let row = c
            .query_one(
                "INSERT INTO data_sources (name, db_type, settings, secrets) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (name) DO UPDATE SET db_type = EXCLUDED.db_type, \
                 settings = EXCLUDED.settings, secrets = EXCLUDED.secrets, updated_at = now() \
                 RETURNING id",
                &[&name, &db_type, &settings, &secrets],
            )
            .await?;
        Ok(row.get(0))
    }

    /// The connection's row, locked until the transaction ends: a move or
    /// another unassignment of it waits.
    pub async fn lock_connection(
        c: &tokio_postgres::Client,
        name: &str,
    ) -> Result<Option<ConnectionRow>, StoreError> {
        let sql = format!("SELECT {CONNECTION_COLS} FROM connections WHERE name = $1 FOR UPDATE");
        Ok(c.query_opt(&sql, &[&name]).await?.as_ref().map(connection_from))
    }

    /// Takes the connection out of organization `org`. `false` when there is
    /// no such row: it is in another organization by now, or none.
    pub async fn delete_connection_of(
        c: &tokio_postgres::Client,
        name: &str,
        org: Uuid,
    ) -> Result<bool, StoreError> {
        Ok(c
            .execute(
                "DELETE FROM connections WHERE name = $1 AND organization_id = $2",
                &[&name, &org],
            )
            .await?
            > 0)
    }

    pub async fn delete_connection(
        c: &tokio_postgres::Client,
        name: &str,
    ) -> Result<bool, StoreError> {
        Ok(
            c.execute("DELETE FROM connections WHERE name = $1", &[&name])
                .await?
                > 0,
        )
    }

    pub async fn create_rule(
        c: &tokio_postgres::Client,
        workspace_id: Uuid,
        description: &str,
        r#type: &str,
        role: RuleRole<'_>,
        folder_id: Option<Uuid>,
        created_by: &str,
    ) -> Result<Rule, StoreError> {
        let sql = format!(
            "INSERT INTO rules (id, workspace_id, description, type, role, role_id, created_by, \
             folder_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {RULE_COLS}"
        );
        let (role, role_id) = role.columns();
        let row = c
            .query_one(
                &sql,
                &[
                    &Uuid::new_v4(),
                    &workspace_id,
                    &description,
                    &r#type,
                    &role,
                    &role_id,
                    &created_by,
                    &folder_id,
                ],
            )
            .await?;
        Ok(rule_from(&row))
    }

    pub async fn update_rule(
        c: &tokio_postgres::Client,
        id: Uuid,
        workspace_id: Uuid,
        description: &str,
        r#type: &str,
        role: RuleRole<'_>,
        folder_id: Option<Uuid>,
    ) -> Result<Option<Rule>, StoreError> {
        let sql = format!(
            "UPDATE rules SET workspace_id = $2, description = $3, type = $4, role = $5, \
             role_id = $6, folder_id = $7 WHERE id = $1 RETURNING {RULE_COLS}"
        );
        let (role, role_id) = role.columns();
        let row = c
            .query_opt(
                &sql,
                &[
                    &id,
                    &workspace_id,
                    &description,
                    &r#type,
                    &role,
                    &role_id,
                    &folder_id,
                ],
            )
            .await?;
        Ok(row.as_ref().map(rule_from))
    }

    pub async fn delete_rule(c: &tokio_postgres::Client, id: Uuid) -> Result<bool, StoreError> {
        Ok(c.execute("DELETE FROM rules WHERE id = $1", &[&id]).await? > 0)
    }

    pub async fn create_role(
        c: &tokio_postgres::Client,
        organization_id: Uuid,
        name: &str,
        permissions: &[String],
        restrictions: &Restrictions,
        created_by: &str,
    ) -> Result<Role, StoreError> {
        let restrictions = restrictions_json(restrictions)?;
        let sql = format!(
            "INSERT INTO roles (id, organization_id, name, permissions, restrictions, created_by) \
             VALUES ($1, $2, $3, $4, $5, $6) RETURNING {ROLE_COLS}"
        );
        let row = c
            .query_one(
                &sql,
                &[
                    &Uuid::new_v4(),
                    &organization_id,
                    &name,
                    &permissions,
                    &restrictions,
                    &created_by,
                ],
            )
            .await?;
        role_from(&row)
    }

    /// Inserts the default roles the organization lacks and returns all
    /// three. A default role takes its key as name, or `<key> (default)`
    /// when a role of that name exists, then `<key> (default 2)`, ...
    pub async fn seed_default_roles(
        c: &tokio_postgres::Client,
        organization_id: Uuid,
        created_by: &str,
    ) -> Result<Vec<Role>, StoreError> {
        let mut out = Vec::with_capacity(DEFAULT_ROLES.len());
        for (key, perms) in DEFAULT_ROLES {
            let sql = format!(
                "SELECT {ROLE_COLS} FROM roles WHERE organization_id = $1 AND builtin = $2"
            );
            if let Some(row) = c.query_opt(&sql, &[&organization_id, &key]).await? {
                out.push(role_from(&row)?);
                continue;
            }
            let mut name = key.to_string();
            let mut n = 1;
            while c
                .query_opt(
                    "SELECT 1 FROM roles WHERE organization_id = $1 AND name = $2",
                    &[&organization_id, &name],
                )
                .await?
                .is_some()
            {
                n += 1;
                name = if n == 2 {
                    format!("{key} (default)")
                } else {
                    format!("{key} (default {})", n - 1)
                };
            }
            let perms: Vec<String> = perms.iter().map(|p| p.to_string()).collect();
            let restrictions = restrictions_json(&Restrictions::default())?;
            let sql = format!(
                "INSERT INTO roles (id, organization_id, name, permissions, restrictions, \
                 created_by, builtin) VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {ROLE_COLS}"
            );
            let row = c
                .query_one(
                    &sql,
                    &[
                        &Uuid::new_v4(),
                        &organization_id,
                        &name,
                        &perms,
                        &restrictions,
                        &created_by,
                        &key,
                    ],
                )
                .await?;
            out.push(role_from(&row)?);
        }
        Ok(out)
    }

    pub async fn update_role(
        c: &tokio_postgres::Client,
        id: Uuid,
        name: &str,
        permissions: &[String],
        restrictions: &Restrictions,
    ) -> Result<Option<Role>, StoreError> {
        let restrictions = restrictions_json(restrictions)?;
        let sql = format!(
            "UPDATE roles SET name = $2, permissions = $3, restrictions = $4 \
             WHERE id = $1 RETURNING {ROLE_COLS}"
        );
        let row = c
            .query_opt(&sql, &[&id, &name, &permissions, &restrictions])
            .await?;
        row.as_ref().map(role_from).transpose()
    }

    /// Fails with `Conflict` while a rule uses the role.
    pub async fn delete_role(c: &tokio_postgres::Client, id: Uuid) -> Result<bool, StoreError> {
        match c.execute("DELETE FROM roles WHERE id = $1", &[&id]).await {
            Ok(n) => Ok(n > 0),
            Err(e) if e.code() == Some(&SqlState::FOREIGN_KEY_VIOLATION) => {
                Err(StoreError::Conflict("role still used by rules".into()))
            }
            Err(e) => Err(e.into()),
        }
    }

    pub async fn create_group(
        c: &tokio_postgres::Client,
        organization_id: Uuid,
        name: &str,
        created_by: &str,
    ) -> Result<Group, StoreError> {
        let sql = format!(
            "INSERT INTO groups (id, organization_id, name, created_by) \
             VALUES ($1, $2, $3, $4) RETURNING {GROUP_COLS}"
        );
        let row = c
            .query_one(&sql, &[&Uuid::new_v4(), &organization_id, &name, &created_by])
            .await?;
        Ok(group_from(&row))
    }

    pub async fn rename_group(
        c: &tokio_postgres::Client,
        id: Uuid,
        name: &str,
    ) -> Result<Option<Group>, StoreError> {
        let sql = format!("UPDATE groups SET name = $2 WHERE id = $1 RETURNING {GROUP_COLS}");
        Ok(c.query_opt(&sql, &[&id, &name]).await?.as_ref().map(group_from))
    }

    pub async fn delete_group(c: &tokio_postgres::Client, id: Uuid) -> Result<bool, StoreError> {
        Ok(c.execute("DELETE FROM groups WHERE id = $1", &[&id]).await? > 0)
    }

    pub async fn create_object(
        c: &tokio_postgres::Client,
        o: &NewObject,
    ) -> Result<StoredObject, StoreError> {
        let sql = format!(
            "INSERT INTO objects (id, workspace_id, type, name, content_type, content, \
             created_by, updated_by, folder_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $7, $8) \
             RETURNING {OBJECT_COLS}"
        );
        let row = c
            .query_one(
                &sql,
                &[
                    &Uuid::new_v4(),
                    &o.workspace_id,
                    &o.r#type,
                    &o.name,
                    &o.content_type,
                    &o.content,
                    &o.created_by,
                    &o.folder_id,
                ],
            )
            .await?;
        Ok(object_from(&row))
    }

    /// Locks the workspace row until the transaction ends: what changes
    /// its folders and their objects' places is serialized per workspace.
    /// `false` when the workspace does not exist.
    pub async fn lock_workspace(
        c: &tokio_postgres::Client,
        id: Uuid,
    ) -> Result<bool, StoreError> {
        Ok(c
            .query_opt("SELECT 1 FROM workspaces WHERE id = $1 FOR UPDATE", &[&id])
            .await?
            .is_some())
    }

    pub async fn folder(c: &tokio_postgres::Client, id: Uuid) -> Result<Option<Folder>, StoreError> {
        let sql = format!("SELECT {FOLDER_COLS} FROM folders WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(folder_from))
    }

    pub async fn folders_of_workspace(
        c: &tokio_postgres::Client,
        workspace_id: Uuid,
    ) -> Result<Vec<Folder>, StoreError> {
        let sql = format!(
            "SELECT {FOLDER_COLS} FROM folders WHERE workspace_id = $1 ORDER BY name, id"
        );
        Ok(c.query(&sql, &[&workspace_id])
            .await?
            .iter()
            .map(folder_from)
            .collect())
    }

    pub async fn object(
        c: &tokio_postgres::Client,
        id: Uuid,
    ) -> Result<Option<StoredObject>, StoreError> {
        let sql = format!("SELECT {OBJECT_COLS} FROM objects WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(object_from))
    }

    /// Moves the object to `folder_id` (`None`: the workspace's root); its
    /// version is left alone. `None` when it does not exist.
    pub async fn set_object_folder(
        c: &tokio_postgres::Client,
        id: Uuid,
        folder_id: Option<Uuid>,
    ) -> Result<Option<StoredObject>, StoreError> {
        let sql =
            format!("UPDATE objects SET folder_id = $2 WHERE id = $1 RETURNING {OBJECT_COLS}");
        let row = c.query_opt(&sql, &[&id, &folder_id]).await?;
        Ok(row.as_ref().map(object_from))
    }

    pub async fn create_folder(
        c: &tokio_postgres::Client,
        workspace_id: Uuid,
        parent_id: Option<Uuid>,
        name: &str,
        restricted: bool,
        created_by: &str,
        kind: &str,
    ) -> Result<Folder, StoreError> {
        let sql = format!(
            "INSERT INTO folders (id, workspace_id, parent_id, name, restricted, created_by, kind) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) RETURNING {FOLDER_COLS}"
        );
        let row = c
            .query_one(
                &sql,
                &[
                    &Uuid::new_v4(),
                    &workspace_id,
                    &parent_id,
                    &name,
                    &restricted,
                    &created_by,
                    &kind,
                ],
            )
            .await?;
        Ok(folder_from(&row))
    }

    pub async fn update_folder(
        c: &tokio_postgres::Client,
        id: Uuid,
        parent_id: Option<Uuid>,
        name: &str,
        restricted: bool,
    ) -> Result<Option<Folder>, StoreError> {
        let sql = format!(
            "UPDATE folders SET parent_id = $2, name = $3, restricted = $4 WHERE id = $1 \
             RETURNING {FOLDER_COLS}"
        );
        let row = c
            .query_opt(&sql, &[&id, &parent_id, &name, &restricted])
            .await?;
        Ok(row.as_ref().map(folder_from))
    }

    /// Deletes an empty folder and the rules scoped to it, returning those
    /// rules. `Conflict` while it has subfolders or objects, `NotFound` when
    /// it does not exist.
    pub async fn delete_folder(
        c: &tokio_postgres::Client,
        id: Uuid,
    ) -> Result<Vec<Rule>, StoreError> {
        let busy = c
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM folders WHERE parent_id = $1) \
                 OR EXISTS (SELECT 1 FROM objects WHERE folder_id = $1)",
                &[&id],
            )
            .await?
            .get::<_, bool>(0);
        if busy {
            return Err(StoreError::Conflict("folder not empty".into()));
        }
        let sql = format!("DELETE FROM rules WHERE folder_id = $1 RETURNING {RULE_COLS}");
        let rules = c.query(&sql, &[&id]).await?.iter().map(rule_from).collect();
        match c.execute("DELETE FROM folders WHERE id = $1", &[&id]).await {
            Ok(0) => Err(StoreError::NotFound),
            Ok(_) => Ok(rules),
            // Something went in since the check.
            Err(e) if e.code() == Some(&SqlState::FOREIGN_KEY_VIOLATION) => {
                Err(StoreError::Conflict("folder not empty".into()))
            }
            Err(e) => Err(e.into()),
        }
    }
}

/// Expands to the same method set on [`Store`] and [`StoreTx`]; `$conn` is the
/// expression yielding a `GenericClient` inside each method.
macro_rules! shared_creates {
    ($conn:expr) => {
        pub async fn create_user(&self, u: &NewUser) -> Result<User, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_user(c, u).await
        }
        pub async fn create_organization(
            &self,
            name: &str,
            slug: &str,
            created_by: &str,
        ) -> Result<Organization, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_organization(c, name, slug, created_by).await
        }
        pub async fn create_workspace(
            &self,
            organization_id: Uuid,
            name: &str,
            created_by: &str,
        ) -> Result<Workspace, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_workspace(c, organization_id, name, created_by).await
        }
        pub async fn create_connection(
            &self,
            name: &str,
            organization_id: Uuid,
            origin: ConnectionOrigin,
        ) -> Result<ConnectionRow, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_connection(c, name, organization_id, origin).await
        }
        /// `true` when a row was deleted. Fails with `Conflict` while
        /// workspaces or connections still reference the organization.
        pub async fn delete_organization(&self, id: Uuid) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_organization(c, id).await
        }
        /// Cascades to the workspace's objects. `true` when a row was deleted.
        pub async fn delete_workspace(&self, id: Uuid) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_workspace(c, id).await
        }
        /// See [`q::move_connection`].
        pub async fn move_connection(
            &self,
            name: &str,
            from: Uuid,
            to: Uuid,
        ) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::move_connection(c, name, from, to).await
        }
        /// See [`q::put_data_source`].
        pub async fn put_data_source(
            &self,
            name: &str,
            db_type: &str,
            settings: &BTreeMap<String, String>,
            secrets: Option<&[u8]>,
        ) -> Result<Uuid, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::put_data_source(c, name, db_type, settings, secrets).await
        }
        /// See [`q::delete_connection_of`].
        pub async fn lock_connection(&self, name: &str) -> Result<Option<ConnectionRow>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::lock_connection(c, name).await
        }
        pub async fn delete_connection_of(&self, name: &str, org: Uuid) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_connection_of(c, name, org).await
        }
        pub async fn delete_connection(&self, name: &str) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_connection(c, name).await
        }
        pub async fn create_rule(
            &self,
            workspace_id: Uuid,
            description: &str,
            r#type: &str,
            role: RuleRole<'_>,
            folder_id: Option<Uuid>,
            created_by: &str,
        ) -> Result<Rule, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_rule(c, workspace_id, description, r#type, role, folder_id, created_by)
                .await
        }
        /// The rule with every field replaced, `None` when it does not exist.
        pub async fn update_rule(
            &self,
            id: Uuid,
            workspace_id: Uuid,
            description: &str,
            r#type: &str,
            role: RuleRole<'_>,
            folder_id: Option<Uuid>,
        ) -> Result<Option<Rule>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::update_rule(c, id, workspace_id, description, r#type, role, folder_id).await
        }
        /// `true` when a row was deleted.
        pub async fn delete_rule(&self, id: Uuid) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_rule(c, id).await
        }
        pub async fn create_role(
            &self,
            organization_id: Uuid,
            name: &str,
            permissions: &[String],
            restrictions: &Restrictions,
            created_by: &str,
        ) -> Result<Role, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_role(
                c,
                organization_id,
                name,
                permissions,
                restrictions,
                created_by,
            )
            .await
        }
        /// Inserts the organization's missing default roles; returns all three.
        pub async fn seed_default_roles(
            &self,
            organization_id: Uuid,
            created_by: &str,
        ) -> Result<Vec<Role>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::seed_default_roles(c, organization_id, created_by).await
        }
        pub async fn update_role(
            &self,
            id: Uuid,
            name: &str,
            permissions: &[String],
            restrictions: &Restrictions,
        ) -> Result<Option<Role>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::update_role(c, id, name, permissions, restrictions).await
        }
        /// `true` when a row was deleted; `Conflict` while a rule uses it.
        pub async fn delete_role(&self, id: Uuid) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_role(c, id).await
        }
        pub async fn create_group(
            &self,
            organization_id: Uuid,
            name: &str,
            created_by: &str,
        ) -> Result<Group, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_group(c, organization_id, name, created_by).await
        }
        pub async fn rename_group(&self, id: Uuid, name: &str) -> Result<Option<Group>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::rename_group(c, id, name).await
        }
        /// `true` when a row was deleted.
        pub async fn delete_group(&self, id: Uuid) -> Result<bool, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_group(c, id).await
        }
        pub async fn create_object(&self, o: &NewObject) -> Result<StoredObject, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_object(c, o).await
        }
        /// The object moved to `folder_id`, `None` when it does not exist.
        pub async fn set_object_folder(
            &self,
            id: Uuid,
            folder_id: Option<Uuid>,
        ) -> Result<Option<StoredObject>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::set_object_folder(c, id, folder_id).await
        }
        /// `Conflict` when a sibling folder already has the name.
        pub async fn create_folder(
            &self,
            workspace_id: Uuid,
            parent_id: Option<Uuid>,
            name: &str,
            restricted: bool,
            created_by: &str,
            kind: &str,
        ) -> Result<Folder, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::create_folder(c, workspace_id, parent_id, name, restricted, created_by, kind).await
        }
        /// The folder with every field replaced, `None` when it does not
        /// exist; `Conflict` when a sibling folder already has the name.
        pub async fn update_folder(
            &self,
            id: Uuid,
            parent_id: Option<Uuid>,
            name: &str,
            restricted: bool,
        ) -> Result<Option<Folder>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::update_folder(c, id, parent_id, name, restricted).await
        }
        /// See [`q::delete_folder`].
        pub async fn delete_folder(&self, id: Uuid) -> Result<Vec<Rule>, StoreError> {
            let guard = $conn(self).await?;
            let c: &tokio_postgres::Client = &guard;
            q::delete_folder(c, id).await
        }
    };
}

#[derive(Clone)]
pub struct Store {
    pool: Pool,
}

impl Store {
    /// Connects and applies the (idempotent) migrations.
    pub async fn connect(url: &str) -> Result<Self, StoreError> {
        Self::connect_with_pool_size(url, 8).await
    }

    /// Like [`Store::connect`] with an explicit pool size (tests use 1).
    pub async fn connect_with_pool_size(url: &str, max_size: usize) -> Result<Self, StoreError> {
        let config: tokio_postgres::Config = url
            .parse()
            .map_err(|e: tokio_postgres::Error| StoreError::Db(e.to_string()))?;
        let manager = Manager::from_config(
            config,
            NoTls,
            ManagerConfig {
                recycling_method: RecyclingMethod::Fast,
            },
        );
        let pool = Pool::builder(manager)
            .max_size(max_size)
            .build()
            .map_err(|e| StoreError::Db(e.to_string()))?;
        let store = Self { pool };
        let c = store.pool.get().await?;
        // Serialize concurrent starts: CREATE TABLE IF NOT EXISTS can race.
        c.batch_execute("SELECT pg_advisory_lock(7263541)").await?;
        let applied = c.batch_execute(MIGRATIONS).await;
        if let Err(e) = c.batch_execute("SELECT pg_advisory_unlock(7263541)").await {
            // Still holding the lock: close the connection instead of pooling it.
            let _ = Object::take(c);
            return Err(e.into());
        }
        applied?;
        drop(c);
        Ok(store)
    }

    pub(crate) async fn conn(&self) -> Result<Object, StoreError> {
        Ok(self.pool.get().await?)
    }

    shared_creates!(Self::conn);

    /// The user with this id (see [`is_uuid`]). A username finds nothing.
    pub async fn user(&self, id: &str) -> Result<Option<User>, StoreError> {
        if !is_uuid(id) {
            return Ok(None);
        }
        let c = self.conn().await?;
        let sql = format!("SELECT {USER_COLS} FROM users WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(user_from))
    }

    /// The user with this e-mail, compared case-insensitively; the oldest
    /// when, from before e-mails were unique, several share it.
    pub async fn user_by_email(&self, email: &str) -> Result<Option<User>, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "SELECT {USER_COLS} FROM users WHERE lower(email) = lower($1) \
             ORDER BY created_at LIMIT 1"
        );
        Ok(c.query_opt(&sql, &[&email]).await?.as_ref().map(user_from))
    }

    pub async fn user_by_username(&self, username: &str) -> Result<Option<User>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {USER_COLS} FROM users WHERE username = $1");
        Ok(c.query_opt(&sql, &[&username])
            .await?
            .as_ref()
            .map(user_from))
    }

    /// `key` names a user by id when it [`is_uuid`] and a user has that id,
    /// else by username.
    pub async fn resolve_user(&self, key: &str) -> Result<Option<User>, StoreError> {
        if is_uuid(key) {
            if let Some(user) = self.user(key).await? {
                return Ok(Some(user));
            }
        }
        self.user_by_username(key).await
    }

    /// The users with these ids, in no particular order; unknown ids are
    /// left out.
    pub async fn users_by_ids(&self, ids: &[String]) -> Result<Vec<User>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {USER_COLS} FROM users WHERE id = ANY($1)");
        Ok(c.query(&sql, &[&ids]).await?.iter().map(user_from).collect())
    }

    /// Whether the one-off data migration `name` completed (`rbac_migrations`).
    pub async fn migration_applied(&self, name: &str) -> Result<bool, StoreError> {
        let c = self.conn().await?;
        Ok(c.query_opt("SELECT 1 FROM rbac_migrations WHERE name = $1", &[&name])
            .await?
            .is_some())
    }

    /// Records that the one-off data migration `name` completed.
    pub async fn record_migration(&self, name: &str) -> Result<(), StoreError> {
        let c = self.conn().await?;
        c.execute(
            "INSERT INTO rbac_migrations (name) VALUES ($1) ON CONFLICT DO NOTHING",
            &[&name],
        )
        .await?;
        Ok(())
    }

    pub async fn users(&self) -> Result<Vec<User>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {USER_COLS} FROM users ORDER BY username");
        Ok(c.query(&sql, &[]).await?.iter().map(user_from).collect())
    }

    pub async fn search_users(&self, s: &Search) -> Result<Page<User>, StoreError> {
        let c = self.conn().await?;
        let q = s.escaped();
        const WHERE: &str = "($1::text IS NULL OR username ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR name ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR email ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR id = lower($1))";
        let sql = format!(
            "SELECT {USER_COLS} FROM users WHERE {WHERE} ORDER BY username LIMIT $2 OFFSET $3"
        );
        let items = c
            .query(&sql, &[&q, &s.limit(), &s.offset()])
            .await?
            .iter()
            .map(user_from)
            .collect();
        let total = c
            .query_one(&format!("SELECT count(*) FROM users WHERE {WHERE}"), &[&q])
            .await?
            .get(0);
        Ok(Page { items, total })
    }

    /// `visible: None` lists every organization.
    pub async fn search_organizations(
        &self,
        visible: Option<&[Uuid]>,
        s: &Search,
    ) -> Result<Page<Organization>, StoreError> {
        let c = self.conn().await?;
        let q = s.escaped();
        let visible = visible.map(<[Uuid]>::to_vec);
        const WHERE: &str = "($1::text IS NULL OR name ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR slug ILIKE '%' || $1 || '%' ESCAPE '\\' OR id::text LIKE lower($1) || '%' ESCAPE '\\') \
             AND ($2::uuid[] IS NULL OR id = ANY($2))";
        let sql = format!(
            "SELECT id, name, slug, created_at, created_by FROM organizations WHERE {WHERE} \
             ORDER BY name, id LIMIT $3 OFFSET $4"
        );
        let items = c
            .query(&sql, &[&q, &visible, &s.limit(), &s.offset()])
            .await?
            .iter()
            .map(org_from)
            .collect();
        let total = c
            .query_one(
                &format!("SELECT count(*) FROM organizations WHERE {WHERE}"),
                &[&q, &visible],
            )
            .await?
            .get(0);
        Ok(Page { items, total })
    }

    /// `visible: None` lists every workspace; `organization` narrows to one.
    pub async fn search_workspaces(
        &self,
        visible: Option<&[Uuid]>,
        organization: Option<Uuid>,
        s: &Search,
    ) -> Result<Page<WorkspaceListing>, StoreError> {
        let c = self.conn().await?;
        let q = s.escaped();
        let visible = visible.map(<[Uuid]>::to_vec);
        const FROM: &str = "FROM workspaces w JOIN organizations o ON o.id = w.organization_id \
             WHERE ($1::text IS NULL OR w.name ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR w.id::text LIKE lower($1) || '%' ESCAPE '\\' \
             OR o.name ILIKE '%' || $1 || '%' ESCAPE '\\') \
             AND ($2::uuid[] IS NULL OR w.id = ANY($2)) \
             AND ($3::uuid IS NULL OR w.organization_id = $3)";
        let sql = format!(
            "SELECT w.id, w.organization_id, w.name, w.created_at, w.created_by, o.name {FROM} \
             ORDER BY o.name, o.id, w.name, w.id LIMIT $4 OFFSET $5"
        );
        let items = c
            .query(
                &sql,
                &[&q, &visible, &organization, &s.limit(), &s.offset()],
            )
            .await?
            .iter()
            .map(|r| WorkspaceListing {
                workspace: workspace_from(r),
                organization_name: r.get(5),
            })
            .collect();
        let total = c
            .query_one(
                &format!("SELECT count(*) {FROM}"),
                &[&q, &visible, &organization],
            )
            .await?
            .get(0);
        Ok(Page { items, total })
    }

    pub async fn all_connections(&self) -> Result<Vec<ConnectionRow>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {CONNECTION_COLS} FROM connections ORDER BY name");
        Ok(c.query(&sql, &[])
            .await?
            .iter()
            .map(connection_from)
            .collect())
    }

    /// `None` fields are left unchanged. `Ok(None)` when the user is unknown;
    /// a username already taken is `Conflict`.
    pub async fn update_user(
        &self,
        id: &str,
        username: Option<String>,
        name: Option<String>,
        email: Option<String>,
        disabled: Option<bool>,
    ) -> Result<Option<User>, StoreError> {
        if let Some(username) = &username {
            check_username(username)?;
        }
        if !is_uuid(id) {
            return Ok(None);
        }
        let c = self.conn().await?;
        let sql = format!(
            "UPDATE users SET username = COALESCE($2, username), name = COALESCE($3, name), \
             email = COALESCE($4, email), disabled = COALESCE($5, disabled), \
             username_changed_at = CASE WHEN $2::text IS NOT NULL AND $2 <> username \
                                        THEN now() ELSE username_changed_at END \
             WHERE id = $1 RETURNING {USER_COLS}"
        );
        Ok(
            c.query_opt(&sql, &[&id, &username, &name, &email, &disabled])
                .await?
                .as_ref()
                .map(user_from),
        )
    }

    /// Deletes the user row; their attributes, saved queries and pending
    /// sign-in tickets go with it, and invitations they sent keep no sender.
    /// `false` when the user is unknown.
    pub async fn delete_user(&self, id: &str) -> Result<bool, StoreError> {
        if !is_uuid(id) {
            return Ok(false);
        }
        let c = self.conn().await?;
        Ok(c.execute("DELETE FROM users WHERE id = $1", &[&id]).await? > 0)
    }

    /// Also bumps `password_changed_at`, invalidating older tokens.
    pub async fn set_password_hash(&self, id: &str, hash: &str) -> Result<(), StoreError> {
        let c = self.conn().await?;
        let n = c
            .execute(
                "UPDATE users SET password_hash = $2, password_changed_at = now() WHERE id = $1",
                &[&id, &hash],
            )
            .await?;
        if n == 0 {
            return Err(StoreError::NotFound);
        }
        Ok(())
    }

    // organizations
    pub async fn organization(&self, id: Uuid) -> Result<Option<Organization>, StoreError> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT id, name, slug, created_at, created_by FROM organizations WHERE id = $1",
                &[&id],
            )
            .await?;
        Ok(row.as_ref().map(org_from))
    }

    pub async fn organization_by_slug(
        &self,
        slug: &str,
    ) -> Result<Option<Organization>, StoreError> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT id, name, slug, created_at, created_by FROM organizations \
                 WHERE slug = $1",
                &[&slug],
            )
            .await?;
        Ok(row.as_ref().map(org_from))
    }

    /// Slugs equal to `base` or starting with `base-`: the ones a new slug
    /// derived from `base` may collide with.
    pub async fn slugs_like(&self, base: &str) -> Result<Vec<String>, StoreError> {
        let c = self.conn().await?;
        let prefix = format!(
            "{}-%",
            base.replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let rows = c
            .query(
                "SELECT slug FROM organizations WHERE slug = $1 OR slug LIKE $2 ESCAPE '\\'",
                &[&base, &prefix],
            )
            .await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    /// Gives every organization without a slug one (oldest first, so the
    /// oldest gets the bare slug), then makes the column `NOT NULL`.
    /// Returns how many rows were filled.
    pub async fn backfill_slugs(&self) -> Result<usize, StoreError> {
        let mut c = self.conn().await?;
        let tx = c.transaction().await?;
        // Serialize concurrent starts.
        tx.batch_execute("SELECT pg_advisory_xact_lock(7263542)")
            .await?;
        let mut taken: std::collections::HashSet<String> = tx
            .query("SELECT slug FROM organizations WHERE slug IS NOT NULL", &[])
            .await?
            .iter()
            .map(|r| r.get(0))
            .collect();
        let missing = tx
            .query(
                "SELECT id, name FROM organizations WHERE slug IS NULL ORDER BY created_at, id",
                &[],
            )
            .await?;
        for row in &missing {
            let id: Uuid = row.get(0);
            let name: String = row.get(1);
            let slug =
                super::slug::unique_slug(&super::slug::slugify(&name), &|s| taken.contains(s));
            tx.execute(
                "UPDATE organizations SET slug = $2 WHERE id = $1",
                &[&id, &slug],
            )
            .await?;
            taken.insert(slug);
        }
        tx.batch_execute("ALTER TABLE organizations ALTER COLUMN slug SET NOT NULL")
            .await?;
        tx.commit().await?;
        Ok(missing.len())
    }

    pub async fn organizations_by_ids(
        &self,
        ids: &[Uuid],
    ) -> Result<Vec<Organization>, StoreError> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT id, name, slug, created_at, created_by FROM organizations \
                 WHERE id = ANY($1) ORDER BY name",
                &[&ids],
            )
            .await?;
        Ok(rows.iter().map(org_from).collect())
    }

    pub async fn update_organization(
        &self,
        id: Uuid,
        name: &str,
    ) -> Result<Option<Organization>, StoreError> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "UPDATE organizations SET name = $2 WHERE id = $1 \
                 RETURNING id, name, slug, created_at, created_by",
                &[&id, &name],
            )
            .await?;
        Ok(row.as_ref().map(org_from))
    }

    // workspaces
    pub async fn workspace(&self, id: Uuid) -> Result<Option<Workspace>, StoreError> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT id, organization_id, name, created_at, created_by \
                 FROM workspaces WHERE id = $1",
                &[&id],
            )
            .await?;
        Ok(row.as_ref().map(workspace_from))
    }

    pub async fn workspaces_by_ids(&self, ids: &[Uuid]) -> Result<Vec<Workspace>, StoreError> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT id, organization_id, name, created_at, created_by \
                 FROM workspaces WHERE id = ANY($1) ORDER BY name",
                &[&ids],
            )
            .await?;
        Ok(rows.iter().map(workspace_from).collect())
    }

    pub async fn workspaces_of_organization(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<Workspace>, StoreError> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT id, organization_id, name, created_at, created_by \
                 FROM workspaces WHERE organization_id = $1 ORDER BY name",
                &[&organization_id],
            )
            .await?;
        Ok(rows.iter().map(workspace_from).collect())
    }

    pub async fn update_workspace(
        &self,
        id: Uuid,
        name: &str,
    ) -> Result<Option<Workspace>, StoreError> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "UPDATE workspaces SET name = $2 WHERE id = $1 \
                 RETURNING id, organization_id, name, created_at, created_by",
                &[&id, &name],
            )
            .await?;
        Ok(row.as_ref().map(workspace_from))
    }

    // roles
    /// The organization's default role with the key, wherever it was renamed.
    pub async fn default_role(
        &self,
        organization_id: Uuid,
        key: &str,
    ) -> Result<Option<Role>, StoreError> {
        let c = self.conn().await?;
        let sql =
            format!("SELECT {ROLE_COLS} FROM roles WHERE organization_id = $1 AND builtin = $2");
        c.query_opt(&sql, &[&organization_id, &key])
            .await?
            .as_ref()
            .map(role_from)
            .transpose()
    }

    pub async fn organization_ids(&self) -> Result<Vec<Uuid>, StoreError> {
        let c = self.conn().await?;
        let rows = c.query("SELECT id FROM organizations ORDER BY id", &[]).await?;
        Ok(rows.iter().map(|r| r.get(0)).collect())
    }

    /// Rules still on a built-in `role`, with their workspace's organization.
    pub async fn rules_with_builtin_role(&self) -> Result<Vec<(Rule, Uuid)>, StoreError> {
        let c = self.conn().await?;
        let cols = RULE_COLS
            .split(", ")
            .map(|c| format!("r.{c}"))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {cols}, w.organization_id FROM rules r \
             JOIN workspaces w ON w.id = r.workspace_id WHERE r.role IS NOT NULL ORDER BY r.id"
        );
        Ok(c.query(&sql, &[])
            .await?
            .iter()
            .map(|r| (rule_from(r), r.get(9)))
            .collect())
    }

    /// Points the rule at the role and clears its built-in `role`.
    pub async fn set_rule_role_id(&self, rule: Uuid, role_id: Uuid) -> Result<bool, StoreError> {
        let c = self.conn().await?;
        Ok(c.execute(
            "UPDATE rules SET role_id = $2, role = NULL WHERE id = $1",
            &[&rule, &role_id],
        )
        .await?
            > 0)
    }

    pub async fn role(&self, id: Uuid) -> Result<Option<Role>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {ROLE_COLS} FROM roles WHERE id = $1");
        c.query_opt(&sql, &[&id])
            .await?
            .as_ref()
            .map(role_from)
            .transpose()
    }

    pub async fn roles_by_ids(&self, ids: &[Uuid]) -> Result<Vec<Role>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {ROLE_COLS} FROM roles WHERE id = ANY($1) ORDER BY name");
        c.query(&sql, &[&ids])
            .await?
            .iter()
            .map(role_from)
            .collect()
    }

    /// The organization's roles by name, each with how many rules use it.
    /// `visible_folders: Some` counts only the rules of the whole workspace
    /// and those scoped to one of these folders.
    pub async fn roles_of_organization(
        &self,
        organization_id: Uuid,
        visible_folders: Option<&[Uuid]>,
    ) -> Result<Vec<RoleListing>, StoreError> {
        let c = self.conn().await?;
        let visible_folders = visible_folders.map(<[Uuid]>::to_vec);
        let sql = format!(
            "SELECT {ROLE_COLS}, (SELECT count(*) FROM rules r WHERE r.role_id = roles.id \
             AND ($2::uuid[] IS NULL OR r.folder_id IS NULL OR r.folder_id = ANY($2))) \
             FROM roles WHERE organization_id = $1 ORDER BY name, id"
        );
        c.query(&sql, &[&organization_id, &visible_folders])
            .await?
            .iter()
            .map(|r| {
                Ok(RoleListing {
                    role: role_from(r)?,
                    rules: r.get(8),
                })
            })
            .collect()
    }

    pub async fn group(&self, id: Uuid) -> Result<Option<Group>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {GROUP_COLS} FROM groups WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(group_from))
    }

    pub async fn groups_by_ids(&self, ids: &[Uuid]) -> Result<Vec<Group>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {GROUP_COLS} FROM groups WHERE id = ANY($1) ORDER BY name, id");
        Ok(c.query(&sql, &[&ids]).await?.iter().map(group_from).collect())
    }

    /// Groups by organization and name. `visible: None` lists those of every
    /// organization; `organization` narrows to one. `q` matches the group's
    /// name, its organization's name or the start of its id.
    pub async fn search_groups(
        &self,
        visible: Option<&[Uuid]>,
        organization: Option<Uuid>,
        s: &Search,
    ) -> Result<Page<GroupListing>, StoreError> {
        let c = self.conn().await?;
        let q = s.escaped();
        let visible = visible.map(<[Uuid]>::to_vec);
        const FROM: &str = "FROM groups g JOIN organizations o ON o.id = g.organization_id \
             WHERE ($1::text IS NULL OR g.name ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR o.name ILIKE '%' || $1 || '%' ESCAPE '\\' OR g.id::text LIKE lower($1) || '%' ESCAPE '\\') \
             AND ($2::uuid[] IS NULL OR g.organization_id = ANY($2)) \
             AND ($3::uuid IS NULL OR g.organization_id = $3)";
        let sql = format!(
            "SELECT g.id, g.organization_id, g.name, g.created_at, g.created_by, o.name {FROM} \
             ORDER BY o.name, g.name, g.id LIMIT $4 OFFSET $5"
        );
        let items = c
            .query(&sql, &[&q, &visible, &organization, &s.limit(), &s.offset()])
            .await?
            .iter()
            .map(|r| GroupListing {
                group: group_from(r),
                organization_name: r.get(5),
            })
            .collect();
        let total = c
            .query_one(
                &format!("SELECT count(*) {FROM}"),
                &[&q, &visible, &organization],
            )
            .await?
            .get(0);
        Ok(Page { items, total })
    }

    /// The user's attributes: name to values.
    pub async fn user_attributes(&self, user: &str) -> Result<Attributes, StoreError> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT name, values FROM user_attributes WHERE user_id = $1",
                &[&user],
            )
            .await?;
        Ok(rows.iter().map(|r| (r.get(0), r.get(1))).collect())
    }

    /// Replaces the user's whole set of attributes, in one transaction.
    pub async fn set_user_attributes(
        &self,
        user: &str,
        attributes: &Attributes,
    ) -> Result<(), StoreError> {
        let mut c = self.conn().await?;
        let tx = c.transaction().await?;
        tx.execute("DELETE FROM user_attributes WHERE user_id = $1", &[&user])
            .await?;
        for (name, values) in attributes {
            tx.execute(
                "INSERT INTO user_attributes (user_id, name, values) VALUES ($1, $2, $3)",
                &[&user, name, values],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// The rules that use the role.
    pub async fn rules_of_role(&self, role_id: Uuid) -> Result<Vec<Rule>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {RULE_COLS} FROM rules WHERE role_id = $1");
        Ok(c.query(&sql, &[&role_id])
            .await?
            .iter()
            .map(rule_from)
            .collect())
    }

    // rules
    pub async fn rule(&self, id: Uuid) -> Result<Option<Rule>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {RULE_COLS} FROM rules WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(rule_from))
    }

    pub async fn rules_by_ids(&self, ids: &[Uuid]) -> Result<Vec<Rule>, StoreError> {
        let c = self.conn().await?;
        let sql =
            format!("SELECT {RULE_COLS} FROM rules WHERE id = ANY($1) ORDER BY description, id");
        Ok(c.query(&sql, &[&ids])
            .await?
            .iter()
            .map(rule_from)
            .collect())
    }

    pub async fn rules_of_workspace(&self, workspace_id: Uuid) -> Result<Vec<Rule>, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "SELECT {RULE_COLS} FROM rules WHERE workspace_id = $1 ORDER BY description, id"
        );
        Ok(c.query(&sql, &[&workspace_id])
            .await?
            .iter()
            .map(rule_from)
            .collect())
    }

    /// Searches the description, type, role, workspace and organization names.
    /// `visible: None` lists the rules of every workspace; `organization`
    /// and `workspace` narrow it.
    pub async fn search_rules(
        &self,
        visible: Option<&[Uuid]>,
        visible_folders: Option<&[Uuid]>,
        organization: Option<Uuid>,
        workspace: Option<Uuid>,
        s: &Search,
    ) -> Result<Page<RuleListing>, StoreError> {
        let c = self.conn().await?;
        let q = s.escaped();
        let visible = visible.map(<[Uuid]>::to_vec);
        let visible_folders = visible_folders.map(<[Uuid]>::to_vec);
        const FROM: &str = "FROM rules r JOIN workspaces w ON w.id = r.workspace_id \
             JOIN organizations o ON o.id = w.organization_id \
             LEFT JOIN roles ro ON ro.id = r.role_id \
             LEFT JOIN folders f ON f.id = r.folder_id \
             WHERE ($1::text IS NULL OR r.description ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR r.type ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR coalesce(r.role, ro.name) ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR ro.builtin ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR w.name ILIKE '%' || $1 || '%' ESCAPE '\\' \
             OR o.name ILIKE '%' || $1 || '%' ESCAPE '\\') \
             AND ($2::uuid[] IS NULL OR w.id = ANY($2)) \
             AND ($3::uuid IS NULL OR w.organization_id = $3) \
             AND ($4::uuid IS NULL OR w.id = $4) \
             AND ($5::uuid[] IS NULL OR r.folder_id IS NULL OR r.folder_id = ANY($5))";
        let sql = format!(
            "SELECT r.id, r.workspace_id, r.description, r.type, r.role, r.role_id, \
             r.created_at, r.created_by, r.folder_id, w.name, o.id, o.name, ro.name, \
             ro.permissions, ro.builtin, f.name {FROM} \
             ORDER BY o.name, o.id, w.name, w.id, r.description, r.id LIMIT $6 OFFSET $7"
        );
        let items = c
            .query(
                &sql,
                &[
                    &q,
                    &visible,
                    &organization,
                    &workspace,
                    &visible_folders,
                    &s.limit(),
                    &s.offset(),
                ],
            )
            .await?
            .iter()
            .map(|r| RuleListing {
                rule: rule_from(r),
                workspace_name: r.get(9),
                organization_id: r.get(10),
                organization_name: r.get(11),
                role: rule_role_row(r, 12),
                folder_name: r.get(15),
            })
            .collect();
        let total = c
            .query_one(
                &format!("SELECT count(*) {FROM}"),
                &[&q, &visible, &organization, &workspace, &visible_folders],
            )
            .await?
            .get(0);
        Ok(Page { items, total })
    }

    // data sources
    pub async fn data_sources(&self) -> Result<Vec<DataSourceRow>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {DATA_SOURCE_COLS} FROM data_sources ORDER BY name");
        Ok(c.query(&sql, &[]).await?.iter().map(data_source_from).collect())
    }

    pub async fn data_source(&self, name: &str) -> Result<Option<DataSourceRow>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {DATA_SOURCE_COLS} FROM data_sources WHERE name = $1");
        Ok(c.query_opt(&sql, &[&name]).await?.as_ref().map(data_source_from))
    }

    pub async fn delete_data_source(&self, name: &str) -> Result<bool, StoreError> {
        let c = self.conn().await?;
        Ok(c.execute("DELETE FROM data_sources WHERE name = $1", &[&name])
            .await?
            > 0)
    }

    // connections
    pub async fn connection(&self, name: &str) -> Result<Option<ConnectionRow>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {CONNECTION_COLS} FROM connections WHERE name = $1");
        let row = c.query_opt(&sql, &[&name]).await?;
        Ok(row.as_ref().map(connection_from))
    }

    pub async fn connections_by_names(
        &self,
        names: &[String],
    ) -> Result<Vec<ConnectionRow>, StoreError> {
        let c = self.conn().await?;
        let sql =
            format!("SELECT {CONNECTION_COLS} FROM connections WHERE name = ANY($1) ORDER BY name");
        let rows = c.query(&sql, &[&names]).await?;
        Ok(rows.iter().map(connection_from).collect())
    }

    pub async fn connections_of_organization(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<ConnectionRow>, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "SELECT {CONNECTION_COLS} FROM connections WHERE organization_id = $1 ORDER BY name"
        );
        let rows = c.query(&sql, &[&organization_id]).await?;
        Ok(rows.iter().map(connection_from).collect())
    }

    // objects
    pub async fn object(&self, id: Uuid) -> Result<Option<StoredObject>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {OBJECT_COLS} FROM objects WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(object_from))
    }

    pub async fn objects_by_ids(&self, ids: &[Uuid]) -> Result<Vec<StoredObject>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {OBJECT_COLS} FROM objects WHERE id = ANY($1) ORDER BY name");
        Ok(c.query(&sql, &[&ids])
            .await?
            .iter()
            .map(object_from)
            .collect())
    }

    /// The objects of a workspace, optionally of one `type`, by name. The
    /// content is left out (empty): listings carry metadata only.
    pub async fn objects_of_workspace(
        &self,
        workspace_id: Uuid,
        r#type: Option<&str>,
    ) -> Result<Vec<StoredObject>, StoreError> {
        let c = self.conn().await?;
        let sql = "SELECT id, workspace_id, type, name, content_type, ''::bytea, version, \
                   created_at, created_by, updated_at, updated_by, folder_id FROM objects \
                   WHERE workspace_id = $1 AND ($2::text IS NULL OR type = $2) \
                   ORDER BY name, id";
        Ok(c.query(sql, &[&workspace_id, &r#type])
            .await?
            .iter()
            .map(object_from)
            .collect())
    }

    /// Optimistic update: succeeds only when the stored version equals
    /// `expected_version`, then increments it. `Conflict` on a stale version,
    /// `NotFound` when the object does not exist. `None` fields are kept.
    pub async fn update_object(
        &self,
        id: Uuid,
        expected_version: i32,
        name: Option<String>,
        content_type: Option<String>,
        content: Option<Vec<u8>>,
        updated_by: &str,
    ) -> Result<StoredObject, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "UPDATE objects SET name = COALESCE($3, name), \
             content_type = COALESCE($4, content_type), content = COALESCE($5, content), \
             version = version + 1, updated_at = now(), updated_by = $6 \
             WHERE id = $1 AND version = $2 RETURNING {OBJECT_COLS}"
        );
        let row = c
            .query_opt(
                &sql,
                &[
                    &id,
                    &expected_version,
                    &name,
                    &content_type,
                    &content,
                    &updated_by,
                ],
            )
            .await?;
        match row {
            Some(r) => Ok(object_from(&r)),
            None => {
                let exists = c
                    .query_opt("SELECT 1 FROM objects WHERE id = $1", &[&id])
                    .await?
                    .is_some();
                if exists {
                    Err(StoreError::Conflict("stale object version".into()))
                } else {
                    Err(StoreError::NotFound)
                }
            }
        }
    }

    pub async fn cube_models_of(&self, organization_id: Uuid) -> Result<Vec<CubeModel>, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "SELECT {CUBE_MODEL_COLS} FROM cube_models WHERE organization_id = $1 ORDER BY name, id"
        );
        Ok(c.query(&sql, &[&organization_id]).await?.iter().map(cube_model_from).collect())
    }

    pub async fn cube_model(&self, id: Uuid) -> Result<Option<CubeModel>, StoreError> {
        let c = self.conn().await?;
        let sql = format!("SELECT {CUBE_MODEL_COLS} FROM cube_models WHERE id = $1");
        Ok(c.query_opt(&sql, &[&id]).await?.as_ref().map(cube_model_from))
    }

    /// A name already used in the organization is `Conflict`.
    pub async fn create_cube_model(
        &self,
        organization_id: Uuid,
        name: &str,
        definition: &serde_json::Value,
        actor: &str,
    ) -> Result<CubeModel, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "INSERT INTO cube_models (id, organization_id, name, definition, created_by, updated_by) \
             VALUES ($1, $2, $3, $4, $5, $5) RETURNING {CUBE_MODEL_COLS}"
        );
        let row = c
            .query_one(&sql, &[&Uuid::new_v4(), &organization_id, &name, definition, &actor])
            .await?;
        Ok(cube_model_from(&row))
    }

    /// Optimistic update like `update_object`: `Conflict` on a stale
    /// version (or a name taken), `NotFound` when the model does not exist.
    /// `None` fields are kept.
    pub async fn update_cube_model(
        &self,
        id: Uuid,
        name: Option<&str>,
        definition: Option<&serde_json::Value>,
        expected_version: i32,
        actor: &str,
    ) -> Result<CubeModel, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "UPDATE cube_models SET name = COALESCE($3, name), \
             definition = COALESCE($4, definition), version = version + 1, \
             updated_at = now(), updated_by = $5 \
             WHERE id = $1 AND version = $2 RETURNING {CUBE_MODEL_COLS}"
        );
        match c
            .query_opt(&sql, &[&id, &expected_version, &name, &definition, &actor])
            .await?
        {
            Some(r) => Ok(cube_model_from(&r)),
            None => Err(self.cube_model_miss(&c, id).await?),
        }
    }

    /// The records of model `model_id`'s last build, by cube name.
    pub async fn cube_model_cubes(&self, model_id: Uuid) -> Result<Vec<BuiltRecord>, StoreError> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT cube_id, cube_name, file_id, built_hash FROM cube_model_cubes \
                 WHERE model_id = $1 ORDER BY cube_name, cube_id",
                &[&model_id],
            )
            .await?;
        Ok(rows.iter().map(built_record_from).collect())
    }

    /// Claims the edit lock of model `model_id` for `user`/`token`: when
    /// `take` is set, or the lock is missing, older than `ttl_secs` or
    /// already holds `token`, it is (re)written with a fresh heartbeat.
    /// Returns the live lock afterwards: ours when claimed, the other
    /// holder's otherwise.
    pub async fn claim_cube_model_lock(
        &self,
        model_id: Uuid,
        user: &str,
        token: &str,
        take: bool,
        ttl_secs: i64,
    ) -> Result<Option<ModelLock>, StoreError> {
        let ttl = ttl_secs as f64;
        let mut c = self.conn().await?;
        let tx = c.transaction().await?;
        tx.query_opt(
            "SELECT 1 FROM cube_model_locks WHERE model_id = $1 FOR UPDATE",
            &[&model_id],
        )
        .await?;
        tx.execute(
            "INSERT INTO cube_model_locks (model_id, user_name, token, heartbeat_at) \
             VALUES ($1, $2, $3, now()) \
             ON CONFLICT (model_id) DO UPDATE \
             SET user_name = EXCLUDED.user_name, token = EXCLUDED.token, heartbeat_at = now() \
             WHERE $4 OR cube_model_locks.token = EXCLUDED.token \
                OR cube_model_locks.heartbeat_at < now() - make_interval(secs => $5)",
            &[&model_id, &user, &token, &take, &ttl],
        )
        .await?;
        let row = tx
            .query_opt(
                "SELECT user_name, token FROM cube_model_locks \
                 WHERE model_id = $1 AND heartbeat_at >= now() - make_interval(secs => $2)",
                &[&model_id, &ttl],
            )
            .await?;
        tx.commit().await?;
        Ok(row.map(|r| ModelLock { user_name: r.get(0), token: r.get(1) }))
    }

    /// Drops the lock of model `model_id` when it holds `token`.
    pub async fn release_cube_model_lock(
        &self,
        model_id: Uuid,
        token: &str,
    ) -> Result<(), StoreError> {
        let c = self.conn().await?;
        c.execute(
            "DELETE FROM cube_model_locks WHERE model_id = $1 AND token = $2",
            &[&model_id, &token],
        )
        .await?;
        Ok(())
    }

    /// The lock of model `model_id` when its last heartbeat is within
    /// `ttl_secs`.
    pub async fn live_cube_model_lock(
        &self,
        model_id: Uuid,
        ttl_secs: i64,
    ) -> Result<Option<ModelLock>, StoreError> {
        let c = self.conn().await?;
        let row = c
            .query_opt(
                "SELECT user_name, token FROM cube_model_locks \
                 WHERE model_id = $1 AND heartbeat_at >= now() - make_interval(secs => $2)",
                &[&model_id, &(ttl_secs as f64)],
            )
            .await?;
        Ok(row.map(|r| ModelLock { user_name: r.get(0), token: r.get(1) }))
    }

    /// The build records of every model of the organization, as
    /// `(model_id, record)` by cube name.
    pub async fn cube_model_cubes_of(
        &self,
        organization_id: Uuid,
    ) -> Result<Vec<(Uuid, BuiltRecord)>, StoreError> {
        let c = self.conn().await?;
        let rows = c
            .query(
                "SELECT r.cube_id, r.cube_name, r.file_id, r.built_hash, r.model_id \
                 FROM cube_model_cubes r JOIN cube_models m ON m.id = r.model_id \
                 WHERE m.organization_id = $1 ORDER BY r.cube_name, r.cube_id",
                &[&organization_id],
            )
            .await?;
        Ok(rows
            .iter()
            .map(|r| (r.get(4), built_record_from(r)))
            .collect())
    }

    /// Replaces the records of model `model_id`'s last build, in one
    /// transaction. The model's version is not bumped; `NotFound` when the
    /// model is gone.
    pub async fn set_cube_model_cubes(
        &self,
        model_id: Uuid,
        records: &[BuiltRecord],
    ) -> Result<(), StoreError> {
        let mut c = self.conn().await?;
        let tx = c.transaction().await?;
        if tx
            .query_opt(
                "SELECT 1 FROM cube_models WHERE id = $1 FOR UPDATE",
                &[&model_id],
            )
            .await?
            .is_none()
        {
            return Err(StoreError::NotFound);
        }
        tx.execute("DELETE FROM cube_model_cubes WHERE model_id = $1", &[&model_id])
            .await?;
        for r in records {
            tx.execute(
                "INSERT INTO cube_model_cubes (model_id, cube_id, cube_name, file_id, built_hash) \
                 VALUES ($1, $2, $3, $4, $5)",
                &[&model_id, &r.cube_id, &r.cube_name, &r.file_id, &r.built_hash],
            )
            .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    /// `Conflict` on a stale version, `NotFound` when it does not exist.
    pub async fn delete_cube_model(&self, id: Uuid, expected_version: i32) -> Result<(), StoreError> {
        let c = self.conn().await?;
        let n = c
            .execute(
                "DELETE FROM cube_models WHERE id = $1 AND version = $2",
                &[&id, &expected_version],
            )
            .await?;
        if n == 0 {
            return Err(self.cube_model_miss(&c, id).await?);
        }
        Ok(())
    }

    async fn cube_model_miss(&self, c: &Object, id: Uuid) -> Result<StoreError, StoreError> {
        let exists = c
            .query_opt("SELECT 1 FROM cube_models WHERE id = $1", &[&id])
            .await?
            .is_some();
        Ok(if exists {
            StoreError::Conflict("stale model version".into())
        } else {
            StoreError::NotFound
        })
    }

    // folders
    pub async fn folder(&self, id: Uuid) -> Result<Option<Folder>, StoreError> {
        let c = self.conn().await?;
        q::folder(&c, id).await
    }

    /// Every folder of the workspace, by name.
    pub async fn folders_of_workspace(&self, workspace_id: Uuid) -> Result<Vec<Folder>, StoreError> {
        let c = self.conn().await?;
        q::folders_of_workspace(&c, workspace_id).await
    }

    pub async fn delete_object(&self, id: Uuid) -> Result<bool, StoreError> {
        let c = self.conn().await?;
        Ok(c.execute("DELETE FROM objects WHERE id = $1", &[&id])
            .await?
            > 0)
    }

    /// Starts a transaction on a dedicated connection.
    pub async fn transaction(&self) -> Result<StoreTx<'_>, StoreError> {
        let c = self.conn().await?;
        c.batch_execute("BEGIN").await?;
        Ok(StoreTx {
            conn: Some(c),
            _store: std::marker::PhantomData,
        })
    }
}

/// A transaction exposing the `create_*` and `delete_*` operations. Dropping it without
/// `commit` discards the connection, which rolls the transaction back.
pub struct StoreTx<'a> {
    conn: Option<Object>,
    _store: std::marker::PhantomData<&'a Store>,
}

impl StoreTx<'_> {
    async fn conn(&self) -> Result<&Object, StoreError> {
        self.conn
            .as_ref()
            .ok_or_else(|| StoreError::Db("transaction already finished".into()))
    }

    shared_creates!(Self::conn);

    /// See [`q::lock_workspace`].
    pub async fn lock_workspace(&self, id: Uuid) -> Result<bool, StoreError> {
        q::lock_workspace(self.conn().await?, id).await
    }

    /// The folder as this transaction sees it.
    pub async fn folder(&self, id: Uuid) -> Result<Option<Folder>, StoreError> {
        q::folder(self.conn().await?, id).await
    }

    /// Every folder of the workspace as this transaction sees it, by name.
    pub async fn folders_of_workspace(&self, workspace_id: Uuid) -> Result<Vec<Folder>, StoreError> {
        q::folders_of_workspace(self.conn().await?, workspace_id).await
    }

    /// The object as this transaction sees it.
    pub async fn object(&self, id: Uuid) -> Result<Option<StoredObject>, StoreError> {
        q::object(self.conn().await?, id).await
    }

    pub async fn commit(mut self) -> Result<(), StoreError> {
        let c = self.conn.take().ok_or(StoreError::NotFound)?;
        match c.batch_execute("COMMIT").await {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = Object::take(c);
                Err(e.into())
            }
        }
    }

    pub async fn rollback(mut self) -> Result<(), StoreError> {
        let c = self.conn.take().ok_or(StoreError::NotFound)?;
        match c.batch_execute("ROLLBACK").await {
            Ok(()) => Ok(()),
            Err(e) => {
                let _ = Object::take(c);
                Err(e.into())
            }
        }
    }
}

impl Drop for StoreTx<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.conn.take() {
            // Detach so the open transaction dies with the connection instead
            // of going back to the pool.
            let _ = Object::take(c);
        }
    }
}

/// A statement of the SQL runner saved for its user (`sql_queries`).
#[derive(Debug, Clone)]
pub struct SqlQuery {
    pub id: Uuid,
    pub connection: String,
    pub name: String,
    pub sql: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

const SQL_QUERY_COLS: &str = "id, connection, name, sql, created_at, updated_at";

fn sql_query_from(r: &Row) -> SqlQuery {
    SqlQuery {
        id: r.get(0),
        connection: r.get(1),
        name: r.get(2),
        sql: r.get(3),
        created_at: r.get(4),
        updated_at: r.get(5),
    }
}

impl Store {
    /// The saved statements of `user`, on `connection` or on every one, the
    /// most recently changed first.
    pub async fn sql_queries(
        &self,
        user: &str,
        connection: Option<&str>,
    ) -> Result<Vec<SqlQuery>, StoreError> {
        let c = self.conn().await?;
        let sql = format!(
            "SELECT {SQL_QUERY_COLS} FROM sql_queries WHERE user_id = $1 \
             AND ($2::text IS NULL OR connection = $2) ORDER BY updated_at DESC, name"
        );
        let rows = c.query(&sql, &[&user, &connection]).await?;
        Ok(rows.iter().map(sql_query_from).collect())
    }

    /// Saves a new statement for `user`; `Invalid` once the user has `max`.
    pub async fn create_sql_query(
        &self,
        user: &str,
        connection: &str,
        name: &str,
        sql: &str,
        max: i64,
    ) -> Result<SqlQuery, StoreError> {
        let c = self.conn().await?;
        let insert = format!(
            "INSERT INTO sql_queries (id, user_id, connection, name, sql) \
             SELECT $1, $2, $3, $4, $5 \
             WHERE (SELECT count(*) FROM sql_queries WHERE user_id = $2) < $6 \
             RETURNING {SQL_QUERY_COLS}"
        );
        let row = c
            .query_opt(&insert, &[&Uuid::new_v4(), &user, &connection, &name, &sql, &max])
            .await?;
        row.as_ref().map(sql_query_from).ok_or_else(|| {
            StoreError::Invalid(format!(
                "You already have {max} saved queries: delete some first"
            ))
        })
    }

    /// Changes the name or the statement of one of `user`'s saved
    /// statements; `None` when the user has no such statement.
    pub async fn update_sql_query(
        &self,
        user: &str,
        id: Uuid,
        name: Option<&str>,
        sql: Option<&str>,
    ) -> Result<Option<SqlQuery>, StoreError> {
        let c = self.conn().await?;
        let update = format!(
            "UPDATE sql_queries SET name = COALESCE($3, name), sql = COALESCE($4, sql), \
             updated_at = now() WHERE id = $1 AND user_id = $2 RETURNING {SQL_QUERY_COLS}"
        );
        let row = c.query_opt(&update, &[&id, &user, &name, &sql]).await?;
        Ok(row.as_ref().map(sql_query_from))
    }

    /// Deletes one of `user`'s saved statements; `false` when there was none.
    pub async fn delete_sql_query(&self, user: &str, id: Uuid) -> Result<bool, StoreError> {
        let c = self.conn().await?;
        let deleted = c
            .execute(
                "DELETE FROM sql_queries WHERE id = $1 AND user_id = $2",
                &[&id, &user],
            )
            .await?;
        Ok(deleted > 0)
    }
}
