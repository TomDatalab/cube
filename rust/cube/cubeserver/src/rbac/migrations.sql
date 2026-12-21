CREATE TABLE IF NOT EXISTS users (
    id text PRIMARY KEY,
    name text,
    email text,
    password_hash text NOT NULL,
    disabled boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    password_changed_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS organizations (
    id uuid PRIMARY KEY,
    name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL
);

ALTER TABLE organizations ADD COLUMN IF NOT EXISTS slug text;
CREATE UNIQUE INDEX IF NOT EXISTS organizations_slug ON organizations (slug);

CREATE TABLE IF NOT EXISTS workspaces (
    id uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id),
    name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL,
    UNIQUE (organization_id, name)
);

CREATE TABLE IF NOT EXISTS connections (
    name text PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id)
);

-- How the connection came to its organization: `created` by the
-- organization (its owners may edit and delete it) or `assigned` by a
-- platform admin (only platform admins may edit and delete it). Rows from
-- before the column existed were all assigned or are treated as such.
ALTER TABLE connections ADD COLUMN IF NOT EXISTS origin text NOT NULL DEFAULT 'assigned';

CREATE TABLE IF NOT EXISTS objects (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    type text NOT NULL,
    name text NOT NULL,
    content_type text NOT NULL,
    content bytea NOT NULL,
    version integer NOT NULL DEFAULT 1,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by text NOT NULL
);

CREATE INDEX IF NOT EXISTS objects_workspace_idx ON objects (workspace_id);

-- A rule: a named role in one workspace. `type` is a free label (e.g.
-- `finance`); `role` (`owner`, `editor` or `viewer`) is what its members
-- hold in the workspace through SpiceDB (`workspace#<role>_rule@rule`,
-- `rule#member@user`); the organization is the workspace's.
CREATE TABLE IF NOT EXISTS rules (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    description text NOT NULL,
    type text NOT NULL,
    role text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL
);

CREATE INDEX IF NOT EXISTS rules_workspace_idx ON rules (workspace_id);

-- Rules from before `role` existed had the role in `type`, restricted to the
-- three roles: it becomes their role, and `type` any label.
-- Only before `role_id` exists: once it does, a rule with an organization's
-- role has no `role`, and filling it would break `rules_one_role` (and with
-- it every boot).
ALTER TABLE rules ADD COLUMN IF NOT EXISTS role text;
DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1 FROM information_schema.columns
        WHERE table_schema = current_schema() AND table_name = 'rules' AND column_name = 'role_id'
    ) THEN
        UPDATE rules SET role = type WHERE role IS NULL;
        ALTER TABLE rules ALTER COLUMN role SET NOT NULL;
    END IF;
END $$;
ALTER TABLE rules DROP CONSTRAINT IF EXISTS rules_type_check;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'rules_role_check') THEN
        ALTER TABLE rules ADD CONSTRAINT rules_role_check
            CHECK (role IN ('owner', 'editor', 'viewer'));
    END IF;
END $$;

-- A role an organization defines: a name and the workspace permissions it
-- grants (`view`, `query`, `read_objects`, `write_objects`, `execute`,
-- `manage`). In SpiceDB each permission is `role#can_<permission>@user:*`;
-- a rule with the role gives its members those permissions in its
-- workspace.
CREATE TABLE IF NOT EXISTS roles (
    id uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name text NOT NULL,
    permissions text[] NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL,
    UNIQUE (organization_id, name)
);

-- A rule holds a built-in role (`role`) or one of its organization's
-- (`role_id`), never both. A role in use cannot be deleted.
ALTER TABLE rules ADD COLUMN IF NOT EXISTS role_id uuid REFERENCES roles (id);
ALTER TABLE rules ALTER COLUMN role DROP NOT NULL;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'rules_one_role') THEN
        ALTER TABLE rules ADD CONSTRAINT rules_one_role
            CHECK ((role IS NULL) <> (role_id IS NULL));
    END IF;
END $$;

CREATE INDEX IF NOT EXISTS rules_role_idx ON rules (role_id);

-- Data restrictions of an organization role (blocked members, row filters)
-- and the attributes of a user those filters read.
ALTER TABLE roles ADD COLUMN IF NOT EXISTS restrictions jsonb NOT NULL DEFAULT '{}';

CREATE TABLE IF NOT EXISTS user_attributes (
    user_id text NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name text NOT NULL,
    values text[] NOT NULL,
    PRIMARY KEY (user_id, name)
);

-- Every data source's settings, with or without an organization (with
-- RBAC on they are kept here, not in cube.yml/.env). `settings` holds the
-- plain `CUBEJS_DB_*` variables; `secrets` the secret ones as a JSON
-- object sealed with AES-256-GCM under CUBE_RBAC_SECRET_KEY.
CREATE TABLE IF NOT EXISTS data_sources (
    id uuid UNIQUE NOT NULL DEFAULT gen_random_uuid(),
    name text PRIMARY KEY,
    db_type text NOT NULL,
    settings jsonb NOT NULL DEFAULT '{}',
    secrets bytea,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- The Cube data model (YAML/Jinja files), one row per file. The owner is
-- `organization_id` (NULL: Platform); `path` is relative to the organization.
CREATE TABLE IF NOT EXISTS model_files (
    id uuid PRIMARY KEY,
    organization_id uuid REFERENCES organizations (id),
    path text NOT NULL,
    content text NOT NULL,
    version integer NOT NULL DEFAULT 1,
    managed_by text,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by text NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS model_files_path_idx
    ON model_files (coalesce(organization_id, '00000000-0000-0000-0000-000000000000'), path);

-- One row; `version` goes up in the same transaction as every model write.
CREATE TABLE IF NOT EXISTS model_state (
    id boolean PRIMARY KEY DEFAULT true CHECK (id),
    version bigint NOT NULL DEFAULT 0
);
INSERT INTO model_state (id, version) VALUES (true, 0) ON CONFLICT DO NOTHING;

-- One-off data migrations: a row per step once it has completed.
CREATE TABLE IF NOT EXISTS rbac_migrations (
    name text PRIMARY KEY,
    applied_at timestamptz NOT NULL DEFAULT now()
);

-- `users_uuid`: a user's id was their username. It becomes a UUID (as
-- lower-case hyphenated text, so `user_attributes.user_id` keeps its type)
-- and the username moves to its own column, NOT NULL UNIQUE. The FK from
-- `user_attributes` cascades the new id. One DO block: all or nothing.
DO $$
DECLARE
    fk text;
BEGIN
    IF EXISTS (SELECT 1 FROM rbac_migrations WHERE name = 'users_uuid') THEN
        RETURN;
    END IF;

    ALTER TABLE users ADD COLUMN IF NOT EXISTS username text;
    UPDATE users SET username = id WHERE username IS NULL;
    ALTER TABLE users ALTER COLUMN username SET NOT NULL;
    IF NOT EXISTS (SELECT 1 FROM pg_constraint
                   WHERE conname = 'users_username_key' AND conrelid = 'users'::regclass) THEN
        ALTER TABLE users ADD CONSTRAINT users_username_key UNIQUE (username);
    END IF;

    FOR fk IN
        SELECT conname FROM pg_constraint
        WHERE conrelid = 'user_attributes'::regclass AND contype = 'f'
    LOOP
        EXECUTE format('ALTER TABLE user_attributes DROP CONSTRAINT %I', fk);
    END LOOP;
    ALTER TABLE user_attributes ADD CONSTRAINT user_attributes_user_id_fkey
        FOREIGN KEY (user_id) REFERENCES users (id)
        ON DELETE CASCADE ON UPDATE CASCADE;

    -- The same test as `store::is_uuid`: canonical form only.
    UPDATE users SET id = gen_random_uuid()::text
    WHERE id !~ '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$';

    INSERT INTO rbac_migrations (name) VALUES ('users_uuid');
END $$;

-- When the username last changed (NULL: never). A token naming the user by
-- username (a legacy `sub`) issued before it no longer authenticates, so a
-- name given up by a rename cannot be picked up by someone else's old token.
ALTER TABLE users ADD COLUMN IF NOT EXISTS username_changed_at timestamptz;

-- The key of a default role of an organization (`owner`, `editor`,
-- `viewer`); one per key per organization. Null for any other role.
ALTER TABLE roles ADD COLUMN IF NOT EXISTS builtin text;
DO $$
BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'roles_builtin_check') THEN
        ALTER TABLE roles ADD CONSTRAINT roles_builtin_check
            CHECK (builtin IN ('owner', 'editor', 'viewer'));
    END IF;
END $$;
CREATE UNIQUE INDEX IF NOT EXISTS roles_builtin_idx
    ON roles (organization_id, builtin) WHERE builtin IS NOT NULL;

-- A group of users of an organization. Its members are in SpiceDB
-- (`group#member@user`), as are the rules it is placed in
-- (`rule#group@group`): there its members are members of the rule.
CREATE TABLE IF NOT EXISTS groups (
    id uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL,
    UNIQUE (organization_id, name)
);

-- A model: a canvas of joined tables (`definition`) built into one Cube YAML
-- cube. `cube_*` record the last build; they do not bump `version`.
CREATE TABLE IF NOT EXISTS cube_models (
    id uuid PRIMARY KEY,
    organization_id uuid NOT NULL REFERENCES organizations (id) ON DELETE CASCADE,
    name text NOT NULL,
    definition jsonb NOT NULL,
    cube_name text,
    cube_file_id uuid,
    cube_built_hash text,
    version int NOT NULL DEFAULT 1,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    updated_by text NOT NULL,
    UNIQUE (organization_id, name)
);

-- What the last build of a model wrote, per cube: its file and the hash of
-- what was written. Moved here from cube_models.cube_file_id/cube_built_hash
-- (cube_models.cube_name stays: it names the converted cube).
CREATE TABLE IF NOT EXISTS cube_model_cubes (
    model_id uuid NOT NULL REFERENCES cube_models (id) ON DELETE CASCADE,
    cube_id text NOT NULL,
    cube_name text NOT NULL,
    file_id uuid NOT NULL,
    built_hash text NOT NULL,
    PRIMARY KEY (model_id, cube_id)
);
INSERT INTO cube_model_cubes (model_id, cube_id, cube_name, file_id, built_hash)
    SELECT id, 'c1', cube_name, cube_file_id, cube_built_hash FROM cube_models
    WHERE cube_name IS NOT NULL AND cube_file_id IS NOT NULL AND cube_built_hash IS NOT NULL
    ON CONFLICT DO NOTHING;
UPDATE cube_models SET cube_file_id = NULL, cube_built_hash = NULL WHERE cube_file_id IS NOT NULL;

-- Who is editing a model: one live lock per model (see handlers::cube_models).
CREATE TABLE IF NOT EXISTS cube_model_locks (
    model_id uuid PRIMARY KEY REFERENCES cube_models (id) ON DELETE CASCADE,
    user_name text NOT NULL,
    token text NOT NULL,
    heartbeat_at timestamptz NOT NULL DEFAULT now()
);

-- Folders of a workspace's objects (dashboards, ...), nested through
-- `parent_id`. In SpiceDB a folder is `folder:<id>#workspace@workspace`,
-- plus, when it is not `restricted`, `inherit_workspace` (at the root) or
-- `inherit_folder` (inside another); see handlers::folders. An object in a
-- folder has `folder_id` (and `object#folder@folder` instead of
-- `object#workspace`); a rule scoped to a folder has `folder_id` too.
CREATE TABLE IF NOT EXISTS folders (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    parent_id uuid REFERENCES folders (id),
    name text NOT NULL,
    restricted boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT now(),
    created_by text NOT NULL
);
CREATE INDEX IF NOT EXISTS folders_workspace_idx ON folders (workspace_id);
-- Sibling folders may share a name: a unique index would let a 409 confirm
-- the name of a restricted folder the caller cannot see. Dropped where an
-- earlier version created it.
DROP INDEX IF EXISTS folders_sibling_name_idx;
ALTER TABLE objects ADD COLUMN IF NOT EXISTS folder_id uuid REFERENCES folders (id);
ALTER TABLE rules ADD COLUMN IF NOT EXISTS folder_id uuid REFERENCES folders (id);
CREATE INDEX IF NOT EXISTS objects_folder_idx ON objects (folder_id);
CREATE INDEX IF NOT EXISTS rules_folder_idx ON rules (folder_id);

-- Each folder holds one kind of object (its `kind`, an object type: the
-- Dashboards and Forms pages each list their own folders). Folders made
-- before kinds hold dashboards, but those holding forms only, and the
-- subfolders beneath them without other objects, are form folders.
ALTER TABLE folders ADD COLUMN IF NOT EXISTS kind text NOT NULL DEFAULT 'dashboard';
WITH RECURSIVE tree AS (
    SELECT f.id FROM folders f
     WHERE f.kind = 'dashboard'
       AND EXISTS (SELECT 1 FROM objects o WHERE o.folder_id = f.id AND o.type = 'form')
       AND NOT EXISTS (SELECT 1 FROM objects o WHERE o.folder_id = f.id AND o.type <> 'form')
    UNION
    SELECT c.id FROM folders c JOIN tree t ON c.parent_id = t.id
     WHERE NOT EXISTS (SELECT 1 FROM objects o WHERE o.folder_id = c.id AND o.type <> 'form')
)
UPDATE folders SET kind = 'form' WHERE id IN (SELECT id FROM tree) AND kind <> 'form';

-- Statements of the SQL runner of the connections, saved for their user as
-- they are written (handlers::sql_queries): each user sees only their own.
-- `connection` is the name the statement runs on; it is not a foreign key,
-- as data sources of `cube.yml` have no row.
CREATE TABLE IF NOT EXISTS sql_queries (
    id uuid PRIMARY KEY,
    user_id text NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    connection text NOT NULL,
    name text NOT NULL,
    sql text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS sql_queries_user_idx ON sql_queries (user_id, connection, updated_at DESC);

-- Accounts (rbac::accounts): e-mailed codes of sign up and password reset,
-- the one-time tickets that follow them (and an OAuth sign-in), OAuth
-- states, and invitations to a workspace by e-mail. Only hashes of codes,
-- tickets and states are kept.
CREATE TABLE IF NOT EXISTS auth_codes (
    email text NOT NULL,
    purpose text NOT NULL CHECK (purpose IN ('signup', 'reset')),
    code_hash text NOT NULL,
    expires_at timestamptz NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (email, purpose)
);
CREATE TABLE IF NOT EXISTS auth_code_sends (
    email text NOT NULL,
    sent_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS auth_code_sends_email_idx ON auth_code_sends (email, sent_at);
CREATE TABLE IF NOT EXISTS auth_tickets (
    token_hash text PRIMARY KEY,
    purpose text NOT NULL,
    email text,
    user_id text REFERENCES users (id) ON DELETE CASCADE,
    remember boolean NOT NULL DEFAULT false,
    name text,
    expires_at timestamptz NOT NULL
);
CREATE TABLE IF NOT EXISTS oauth_states (
    state_hash text PRIMARY KEY,
    provider text NOT NULL,
    verifier text NOT NULL,
    remember boolean NOT NULL DEFAULT false,
    expires_at timestamptz NOT NULL
);
CREATE TABLE IF NOT EXISTS invitations (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    email text NOT NULL,
    role text NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    invited_by text REFERENCES users (id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    accepted_at timestamptz,
    accepted_by text REFERENCES users (id) ON DELETE SET NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS invitations_pending_idx
    ON invitations (workspace_id, email) WHERE accepted_at IS NULL;
CREATE INDEX IF NOT EXISTS invitations_email_idx ON invitations (email) WHERE accepted_at IS NULL;
ALTER TABLE organizations ADD COLUMN IF NOT EXISTS industry text;
ALTER TABLE organizations ADD COLUMN IF NOT EXISTS image text;
-- E-mails are looked up case-insensitively (sign in by e-mail, sign up,
-- password reset). Not unique: admins may give several users one address;
-- sign up refuses an address that has an account, and a sign-in by e-mail
-- finds the oldest.
CREATE INDEX IF NOT EXISTS users_email_lower_idx ON users (lower(email));
-- Sign-in hardening: each kind of e-mail has its own hourly count, and an
-- OAuth sign-in (its state and its ticket) belongs to the browser that
-- started it.
ALTER TABLE auth_code_sends ADD COLUMN IF NOT EXISTS purpose text NOT NULL DEFAULT 'signup';
CREATE INDEX IF NOT EXISTS auth_code_sends_kind_idx ON auth_code_sends (email, purpose, sent_at);
ALTER TABLE oauth_states ADD COLUMN IF NOT EXISTS browser_hash text;
ALTER TABLE auth_tickets ADD COLUMN IF NOT EXISTS browser_hash text;
-- Data pipelines (Data Engineering > Data Ingestion / Pipeline): the saved
-- definitions, versioned, and their runs with metrics and logs.
CREATE TABLE IF NOT EXISTS pipelines (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    name text NOT NULL,
    description text NOT NULL DEFAULT '',
    mode text NOT NULL DEFAULT 'batch',
    definition jsonb NOT NULL,
    version integer NOT NULL DEFAULT 1,
    schedule jsonb,
    schedule_user text REFERENCES users (id) ON DELETE SET NULL,
    next_run_at timestamptz,
    created_by text,
    updated_by text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS pipelines_workspace_idx ON pipelines (workspace_id, name);
-- A pipeline saved as a custom component, dropped in other pipelines as one node.
ALTER TABLE pipelines ADD COLUMN IF NOT EXISTS kind text NOT NULL DEFAULT 'pipeline'
    CHECK (kind IN ('pipeline', 'component'));
CREATE INDEX IF NOT EXISTS pipelines_next_run_idx ON pipelines (next_run_at) WHERE next_run_at IS NOT NULL;
CREATE TABLE IF NOT EXISTS pipeline_runs (
    id uuid PRIMARY KEY,
    pipeline_id uuid NOT NULL REFERENCES pipelines (id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces (id) ON DELETE CASCADE,
    pipeline_version integer NOT NULL,
    pipeline_name text NOT NULL,
    mode text NOT NULL DEFAULT 'batch',
    definition jsonb NOT NULL,
    status text NOT NULL CHECK (status IN ('queued', 'running', 'succeeded', 'failed', 'cancelled')),
    trigger text NOT NULL CHECK (trigger IN ('manual', 'api', 'schedule')),
    run_by text,
    run_by_name text,
    params jsonb NOT NULL DEFAULT '{}',
    queued_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    finished_at timestamptz,
    rows_read bigint NOT NULL DEFAULT 0,
    rows_written bigint NOT NULL DEFAULT 0,
    bytes_written bigint NOT NULL DEFAULT 0,
    nodes jsonb NOT NULL DEFAULT '{}',
    logs jsonb NOT NULL DEFAULT '[]',
    outputs jsonb NOT NULL DEFAULT '[]',
    stream jsonb,
    error text
);
-- Time per stage (read, transform, write) and the partitions of a run.
ALTER TABLE pipeline_runs ADD COLUMN IF NOT EXISTS stats jsonb;
CREATE INDEX IF NOT EXISTS pipeline_runs_pipeline_idx ON pipeline_runs (pipeline_id, queued_at DESC);
CREATE INDEX IF NOT EXISTS pipeline_runs_workspace_idx ON pipeline_runs (workspace_id, queued_at DESC);
CREATE INDEX IF NOT EXISTS pipeline_runs_open_idx ON pipeline_runs (status) WHERE status IN ('queued', 'running');
