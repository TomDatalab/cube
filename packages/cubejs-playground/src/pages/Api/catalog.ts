// Every endpoint of this server's API, by section, for the API page.
// `api-catalog.test.ts` checks it against the server's routes, so a new
// route without an entry here fails the tests.

export type Method = 'GET' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

export type Endpoint = {
  method: Method;
  // Relative to the API prefix (the base path, e.g. `/cube`), unless
  // `absolute`. `:name` segments are filled in on the console.
  path: string;
  absolute?: boolean;
  summary: string;
  // Who may call it: a token scope, a role, or "anyone".
  who: string;
  body?: unknown;
  // Query string to start from, e.g. `?q=&limit=50`.
  query?: string;
};

export type Section = {
  key: string;
  title: string;
  description: string;
  endpoints: Endpoint[];
};

const ORDERS_QUERY = { query: { measures: ['Orders.count'], dimensions: ['Orders.status'], limit: 10 } };

export const SECTIONS: Section[] = [
  {
    key: 'data',
    title: 'Data queries',
    description:
      'Read the data model and run queries in Cube\'s JSON format. With RBAC on, every call of a '
      + 'non-admin needs X-Cube-Workspace and sees only the cubes released to that workspace.',
    endpoints: [
      { method: 'GET', path: '/v1/meta', summary: 'The data model: cubes, views, their members', who: 'meta scope' },
      { method: 'GET', path: '/v1/meta/groups', summary: 'The model\'s folders and groups of members', who: 'meta scope' },
      { method: 'POST', path: '/v1/load', summary: 'Run a query and get its rows', who: 'data scope', body: ORDERS_QUERY },
      { method: 'GET', path: '/v1/load', summary: 'Run a query given in the query string', who: 'data scope', query: '?query={"measures":["Orders.count"]}' },
      { method: 'POST', path: '/v1/subscribe', summary: 'The same as load, the path the JS client polls', who: 'data scope', body: ORDERS_QUERY },
      { method: 'GET', path: '/v1/subscribe', summary: 'Subscribe with the query in the query string', who: 'data scope', query: '?query={"measures":["Orders.count"]}' },
      { method: 'POST', path: '/v1/sql', summary: 'The SQL a query would run, without running it', who: 'data scope', body: ORDERS_QUERY },
      { method: 'GET', path: '/v1/sql', summary: 'The SQL of a query given in the query string', who: 'data scope', query: '?query={"measures":["Orders.count"]}' },
      { method: 'POST', path: '/v1/dry-run', summary: 'Check and normalize a query', who: 'data scope', body: ORDERS_QUERY },
      { method: 'GET', path: '/v1/dry-run', summary: 'Dry run of a query in the query string', who: 'data scope', query: '?query={"measures":["Orders.count"]}' },
      { method: 'DELETE', path: '/v1/running-query/:requestId', summary: 'Cancel a running query by its request id', who: 'data scope' },
    ],
  },
  {
    key: 'graphql',
    title: 'GraphQL and real time',
    description: 'The same data through GraphQL, and pushed over a WebSocket.',
    endpoints: [
      {
        method: 'POST', path: '/graphql', summary: 'A GraphQL query', who: 'graphql scope', body: { query: '{ cube { orders { count status } } }' },
      },
      { method: 'GET', path: '/graphql', summary: 'GraphQL with the query in the query string (and the GraphiQL page)', who: 'graphql scope', query: '?query={ __schema { queryType { name } } }' },
      {
        method: 'POST', path: '/v1/graphql-to-json', summary: 'The JSON query a GraphQL query becomes', who: 'graphql scope', body: { query: '{ cube { orders { count } } }' },
      },
      { method: 'GET', path: '/ws', summary: 'WebSocket: subscriptions and real-time results (open it with a WebSocket client)', who: 'data scope' },
    ],
  },
  {
    key: 'sql',
    title: 'SQL',
    description: 'Query the model in SQL, and turn SQL into Cube queries.',
    endpoints: [
      {
        method: 'POST', path: '/v1/cubesql', summary: 'Run SQL against the model (rows back)', who: 'platform admin', body: { query: 'SELECT status, MEASURE(count) FROM orders GROUP BY 1' },
      },
      {
        method: 'POST', path: '/v1/convert-query', summary: 'Convert SQL to a Cube query', who: 'platform admin', body: { input: 'sql', query: 'SELECT status FROM orders' },
      },
    ],
  },
  {
    key: 'model',
    title: 'Data model files',
    description:
      'The YAML/Jinja files of the model, per organization and for the Platform, kept in the database. '
      + 'A write reloads the model at once.',
    endpoints: [
      { method: 'GET', path: '/v1/organizations/:id/model', summary: 'An organization\'s files, cubes, tables and problems', who: 'org owner' },
      { method: 'GET', path: '/v1/organizations/:id/model/files/:file', summary: 'One file of an organization', who: 'org owner' },
      {
        method: 'PUT', path: '/v1/organizations/:id/model/files/:file', summary: 'Write a file (with the version read, to catch a concurrent change)', who: 'org owner', body: { content: 'cubes: []\n', version: 1 },
      },
      { method: 'DELETE', path: '/v1/organizations/:id/model/files/:file', summary: 'Delete a file', who: 'org owner' },
      {
        method: 'POST', path: '/v1/organizations/:id/model/generate', summary: 'Generate cubes from tables of the organization\'s connections', who: 'org owner', body: { tables: [['public', 'orders']] },
      },
      { method: 'GET', path: '/v1/organizations/:id/cube-models', summary: 'An organization\'s models (tables joined on a canvas, built into one cube)', who: 'org owner' },
      {
        method: 'POST',
        path: '/v1/organizations/:id/cube-models',
        summary: 'Create a model',
        who: 'org owner',
        body: {
          name: 'Orders',
          definition: {
            dataSource: 'default', tables: [{ alias: 'orders', schema: 'public', table: 'orders', x: 0, y: 0 }], primary: 'orders', primaryKey: 'id', joins: [],
          },
        },
      },
      { method: 'GET', path: '/v1/cube-models/:id', summary: 'One model', who: 'org owner' },
      {
        method: 'PUT', path: '/v1/cube-models/:id', summary: 'Rename a model or change its tables and links (with the version read)', who: 'org owner', body: { name: 'Orders', version: 1 },
      },
      { method: 'DELETE', path: '/v1/cube-models/:id', summary: 'Delete a model; its cube file stays', who: 'org owner', query: '?version=1' },
      {
        method: 'POST', path: '/v1/cube-models/:id/build', summary: 'Build the model into its cube file (force: over a file edited by hand)', who: 'org owner', body: { force: false },
      },
      {
        method: 'POST', path: '/v1/cube-models/:id/create-tables', summary: 'Create the model\'s draft tables in its database (dryRun: only list the statements)', who: 'org owner with execute', body: { version: 1, dryRun: true },
      },
      {
        method: 'POST', path: '/v1/cube-models/:id/sql', summary: 'The SQL script of a model definition in its connection\'s dialect (runs nothing)', who: 'org owner', body: { definition: {}, options: { drop: false, onlyNew: false } },
      },
      {
        method: 'POST', path: '/v1/cube-models/:id/lock', summary: 'Claim or renew the edit lock of a model (held: false while someone else edits it)', who: 'org owner', body: { token: 'tab-token' },
      },
      {
        method: 'POST', path: '/v1/cube-models/:id/lock/take', summary: 'Take the edit lock of a model from whoever holds it', who: 'org owner', body: { token: 'tab-token' },
      },
      {
        method: 'DELETE', path: '/v1/cube-models/:id/lock', summary: 'Release the edit lock of a model held by the token', who: 'org owner', query: '?token=tab-token',
      },
      { method: 'GET', path: '/v1/platform/model', summary: 'The Platform\'s files, cubes and problems', who: 'platform admin' },
      { method: 'GET', path: '/v1/platform/model/files/:file', summary: 'One Platform file', who: 'platform admin' },
      {
        method: 'PUT', path: '/v1/platform/model/files/:file', summary: 'Write a Platform file', who: 'platform admin', body: { content: 'cubes: []\n', version: 1 },
      },
      { method: 'DELETE', path: '/v1/platform/model/files/:file', summary: 'Delete a Platform file', who: 'platform admin' },
      {
        method: 'POST', path: '/v1/platform/model/generate', summary: 'Generate Platform cubes from tables', who: 'platform admin', body: { tables: [['public', 'orders']] },
      },
      {
        method: 'PUT', path: '/v1/model/files/:file/organization', summary: 'Move a file to another organization (or the Platform)', who: 'platform admin', body: { organizationId: null },
      },
      { method: 'GET', path: '/v1/model/export', summary: 'Every file of the model, to back it up', who: 'platform admin' },
      {
        method: 'POST', path: '/v1/model/import', summary: 'Write files as the export lists them, all or none (created or replaced)', who: 'platform admin', body: { files: [{ path: 'digital/orders.yml', content: 'cubes: []\n' }] },
      },
      { method: 'GET', path: '/v1/model/sync/:connection/context', summary: 'What a model sync of a connection starts from', who: 'sync user' },
      {
        method: 'PUT', path: '/v1/model/sync/:connection', summary: 'Replace the files a connection\'s sync manages', who: 'sync user', body: { files: [{ path: 'orders.yml', content: 'cubes: []\n' }], context: { taken: [], covered: {} } },
      },
    ],
  },
  {
    key: 'data-sources',
    title: 'Data sources and execution',
    description:
      'The database connections the server reads, their settings (secrets included) and running '
      + 'statements on them. These scopes are granted only through CUBEJS_DEFAULT_API_SCOPES.',
    endpoints: [
      { method: 'GET', path: '/v1/data-sources', summary: 'Every data source, with its owner', who: 'data_sources scope, platform admin' },
      {
        method: 'POST', path: '/v1/data-sources', summary: 'Add a data source (with RBAC on, for an organization)', who: 'data_sources scope, platform admin', body: { name: 'example', organizationId: '<organization id>', variables: { CUBEJS_DB_TYPE: 'sqlite', CUBEJS_DB_NAME: '/tmp/cube-example.db' } },
      },
      { method: 'POST', path: '/v1/data-sources/test', summary: 'Test a connection', who: 'data_sources scope, platform admin', body: { dataSource: 'default' } },
      { method: 'GET', path: '/v1/data-sources/:name', summary: 'One data source\'s settings', who: 'data_sources scope, platform admin' },
      {
        method: 'PUT', path: '/v1/data-sources/:name', summary: 'Edit a data source', who: 'data_sources scope, platform admin', body: { variables: { CUBEJS_DB_NAME: '/tmp/cube-example-2.db' } },
      },
      { method: 'DELETE', path: '/v1/data-sources/:name', summary: 'Delete a data source', who: 'data_sources scope, platform admin' },
      { method: 'GET', path: '/v1/connectors', summary: 'The database types this server can connect to', who: 'meta scope' },
      {
        method: 'GET', path: '/v1/map-layers/:key', summary: 'A 256px PNG of a public map layer whose server a browser cannot read (ANEEL: wind, solar, power-plants, transmission), for a Web Mercator box', who: 'any signed-in user', query: '?bbox=-5009377,-2504688,-3757032,-1252344',
      },
      {
        method: 'POST', path: '/v1/execute', summary: 'Run a statement on a connection (DDL, tables, views...)', who: 'execute scope, workspace owner', body: { connection: 'default', query: 'SELECT 1' },
      },
      {
        method: 'POST', path: '/v1/connections/:name/sql', summary: 'Run one statement on a connection (the SQL runner). A SELECT runs with your RBAC: each table it reads is narrowed to the columns and rows your rules allow. Any other statement (INSERT, UPDATE, DELETE, CREATE, DROP, ALTER, TRUNCATE...) runs as written with workspace#sql_write; one that removes or changes data answers 409 with problems.confirm until sent again with confirm: true', who: 'data scope, workspace#query on X-Cube-Workspace, a connection of its organization; workspace#sql_write (a role that grants it, an organization admin or a platform admin) for any statement but a SELECT', body: { sql: 'SELECT * FROM public.orders', limit: 100, confirm: false },
      },
      { method: 'GET', path: '/v1/connections/:name/sql-tables', summary: 'The modeled tables of a connection and the columns you may read of each (the SQL runner)', who: 'data scope, workspace#query on X-Cube-Workspace' },
      { method: 'GET', path: '/v1/sql-connections', summary: 'The connections you may run a SELECT on: every one for a platform admin, otherwise those of the workspace\'s organization (the SQL runner)', who: 'data scope, workspace#query on X-Cube-Workspace' },
      { method: 'GET', path: '/v1/sql-queries', summary: 'Your saved SQL runner statements, the most recently changed first', who: 'any user (only their own)', query: '?connection=default' },
      {
        method: 'POST', path: '/v1/sql-queries', summary: 'Save a SQL runner statement for yourself (the editor saves as you type)', who: 'any user', body: { connection: 'default', name: 'Query 1', sql: 'SELECT 1' },
      },
      {
        method: 'PATCH', path: '/v1/sql-queries/:id', summary: 'Rename or rewrite one of your saved statements', who: 'its user', body: { sql: 'SELECT 2' },
      },
      { method: 'DELETE', path: '/v1/sql-queries/:id', summary: 'Delete one of your saved statements', who: 'its user' },
    ],
  },
  {
    key: 'pre-aggregations',
    title: 'Pre-aggregations',
    description: 'Rollups: whether a query can use one, and building them.',
    endpoints: [
      { method: 'POST', path: '/v1/pre-aggregations/can-use', summary: 'Whether a query can be served by a pre-aggregation', who: 'platform admin', body: ORDERS_QUERY },
      { method: 'POST', path: '/v1/pre-aggregations/jobs', summary: 'Start building pre-aggregations, or read the jobs', who: 'jobs scope, platform admin', body: { action: 'post', selector: { contexts: [{ securityContext: {} }], timezones: ['UTC'] } } },
      { method: 'GET', path: '/cube-system/v1/pre-aggregations', absolute: true, summary: 'Every pre-aggregation of the model', who: 'platform admin, Playground token' },
      { method: 'GET', path: '/cube-system/v1/pre-aggregations/security-contexts', absolute: true, summary: 'The security contexts pre-aggregations are built for', who: 'platform admin, Playground token' },
      { method: 'GET', path: '/cube-system/v1/pre-aggregations/timezones', absolute: true, summary: 'The time zones they are built for', who: 'platform admin, Playground token' },
      { method: 'POST', path: '/cube-system/v1/pre-aggregations/partitions', absolute: true, summary: 'The partitions of pre-aggregations', who: 'platform admin, Playground token', body: { query: { preAggregations: [] } } },
      { method: 'POST', path: '/cube-system/v1/pre-aggregations/preview', absolute: true, summary: 'Preview a pre-aggregation\'s rows', who: 'platform admin, Playground token', body: { query: {} } },
      { method: 'POST', path: '/cube-system/v1/pre-aggregations/build', absolute: true, summary: 'Build pre-aggregations now', who: 'platform admin, Playground token', body: { query: {} } },
      { method: 'POST', path: '/cube-system/v1/pre-aggregations/queue', absolute: true, summary: 'The build queue', who: 'platform admin, Playground token', body: { query: {} } },
      { method: 'POST', path: '/cube-system/v1/pre-aggregations/cancel', absolute: true, summary: 'Cancel queued builds', who: 'platform admin, Playground token', body: { query: {} } },
    ],
  },
  {
    key: 'auth',
    title: 'Authentication',
    description:
      'With RBAC on, a user logs in with username (or e-mail) and password and sends the token as '
      + '"Authorization: Bearer <token>". Service tokens are for programs. New people sign up with a '
      + 'code e-mailed to them; a forgotten password is reset the same way.',
    endpoints: [
      {
        method: 'POST', path: '/v1/auth/login', summary: 'Log in: a token, its expiry and the user ("remember" for a 30-day token)', who: 'anyone', body: { username: 'ana@example.com', password: 'her-password', remember: false },
      },
      { method: 'GET', path: '/v1/auth/options', summary: 'What the sign-in page offers: sign up, providers, links', who: 'anyone' },
      { method: 'POST', path: '/v1/auth/signup/start', summary: 'E-mail a sign-up code', who: 'anyone', body: { email: 'ana@example.com' } },
      { method: 'POST', path: '/v1/auth/signup/verify', summary: 'Check the code: a ticket and the pending invitations', who: 'anyone', body: { email: 'ana@example.com', code: '123456' } },
      { method: 'POST', path: '/v1/auth/signup/complete', summary: 'Create the account and log in', who: 'anyone with a ticket', body: { ticket: '', name: 'Ana', password: 'a-long-password', remember: false } },
      { method: 'POST', path: '/v1/auth/password/forgot', summary: 'E-mail a password reset code', who: 'anyone', body: { email: 'ana@example.com' } },
      { method: 'POST', path: '/v1/auth/password/verify', summary: 'Check the reset code: a ticket', who: 'anyone', body: { email: 'ana@example.com', code: '123456' } },
      { method: 'POST', path: '/v1/auth/password/reset', summary: 'Set a new password; older tokens stop working', who: 'anyone with a ticket', body: { ticket: '', newPassword: 'a-new-long-password' } },
      { method: 'GET', path: '/v1/auth/oauth/:provider/start', summary: 'Sign in with Google, Microsoft or GitHub (a redirect)', who: 'anyone' },
      { method: 'GET', path: '/v1/auth/oauth/:provider/callback', summary: 'Where the provider sends the browser back', who: 'the provider' },
      { method: 'POST', path: '/v1/auth/oauth/exchange', summary: 'Trade the one-time ticket of an OAuth sign-in for a token', who: 'anyone with a ticket', body: { ticket: '' } },
      { method: 'GET', path: '/v1/me/invitations', summary: 'Invitations waiting for one\'s e-mail', who: 'the user' },
      { method: 'POST', path: '/v1/invitations/:id/accept', summary: 'Join the invitation\'s workspace', who: 'the invited user' },
      { method: 'POST', path: '/v1/onboarding/organization', summary: 'Create one\'s first organization and workspace', who: 'a user in no organization', body: { name: 'Acme', industry: 'Energy', workspace: 'Analytics' } },
      {
        method: 'PUT', path: '/v1/auth/password', summary: 'Change one\'s own password', who: 'the user', body: { currentPassword: 'old-password', newPassword: 'a-new-long-password' },
      },
      {
        method: 'POST', path: '/v1/users/:id/tokens', summary: 'A service token for a user, valid as long as a login', who: 'platform admin',
      },
    ],
  },
  {
    key: 'users',
    title: 'Users',
    description: 'Accounts. There is no delete: disable a user instead.',
    endpoints: [
      { method: 'GET', path: '/v1/users', summary: 'Search users', who: 'platform admin', query: '?q=&limit=50&offset=0' },
      {
        method: 'POST', path: '/v1/users', summary: 'Create a user', who: 'platform admin', body: { username: 'ana', name: 'Ana', email: 'ana@example.com', password: 'a-long-password' },
      },
      {
        method: 'PATCH', path: '/v1/users/:id', summary: 'Edit or disable a user', who: 'platform admin', body: { name: 'Ana Maria', disabled: false },
      },
      {
        method: 'DELETE', path: '/v1/users/:id', summary: 'Delete a user and every access they have (not oneself, not an organization\'s only owner)', who: 'platform admin',
      },
      {
        method: 'PUT', path: '/v1/users/:id/password', summary: 'Set a user\'s password', who: 'platform admin', body: { password: 'a-new-long-password' },
      },
      { method: 'GET', path: '/v1/users/:id/attributes', summary: 'A user\'s attributes (read by row filters)', who: 'platform admin' },
      {
        method: 'PUT', path: '/v1/users/:id/attributes', summary: 'Replace a user\'s attributes', who: 'platform admin', body: { attributes: { region: ['south'] } },
      },
      { method: 'GET', path: '/v1/users/:id/access', summary: 'What the user can reach, and why (the access graph)', who: 'platform admin' },
      {
        method: 'GET',
        path: '/v1/users/:id/permissions',
        summary: 'What the user reaches, as lists: organizations, groups, rules, roles, workspaces, connections, cubes and objects, each with its permissions',
        who: 'platform admin',
      },
    ],
  },
  {
    key: 'organizations',
    title: 'Organizations and connections',
    description: 'Organizations own workspaces, connections, roles, groups and their part of the model.',
    endpoints: [
      { method: 'GET', path: '/v1/organizations', summary: 'Search the organizations the caller sees', who: 'any member', query: '?q=&limit=50&offset=0' },
      {
        method: 'POST', path: '/v1/organizations', summary: 'Create an organization with its first owner', who: 'platform admin', body: { name: 'Acme', owner: 'ana' },
      },
      { method: 'GET', path: '/v1/organizations/:id', summary: 'One organization', who: 'any member' },
      { method: 'PATCH', path: '/v1/organizations/:id', summary: 'Rename an organization', who: 'org owner', body: { name: 'Acme Inc.' } },
      { method: 'DELETE', path: '/v1/organizations/:id', summary: 'Delete an empty organization', who: 'org owner' },
      { method: 'PUT', path: '/v1/organizations/:id/owners/:user', summary: 'Make a user an owner', who: 'org owner' },
      { method: 'DELETE', path: '/v1/organizations/:id/owners/:user', summary: 'Remove an owner', who: 'org owner' },
      { method: 'GET', path: '/v1/organizations/:id/connections', summary: 'The organization\'s connections', who: 'org owner' },
      {
        method: 'POST', path: '/v1/organizations/:id/connections', summary: 'Add a connection for the organization', who: 'org owner', body: { name: 'acme_pg', variables: { CUBEJS_DB_TYPE: 'postgres' } },
      },
      { method: 'GET', path: '/v1/connections', summary: 'Every connection and its organization', who: 'platform admin' },
      {
        method: 'PUT', path: '/v1/connections/:name', summary: 'Edit a connection', who: 'org owner (created), platform admin (assigned)', body: { variables: {} },
      },
      { method: 'DELETE', path: '/v1/connections/:name', summary: 'Delete a connection', who: 'org owner (created), platform admin (assigned)' },
      {
        method: 'PUT', path: '/v1/connections/:name/organization', summary: 'Assign a data source to an organization, or move it', who: 'platform admin', body: { organizationId: '<organization id>' },
      },
      { method: 'DELETE', path: '/v1/connections/:name/organization', summary: 'Give a connection back to the Platform', who: 'platform admin' },
      { method: 'GET', path: '/v1/organizations/:id/model-members', summary: 'The members a role can filter or block', who: 'org owner' },
    ],
  },
  {
    key: 'workspaces',
    title: 'Workspaces',
    description: 'Where people query: members with a role, and the connections released to them.',
    endpoints: [
      { method: 'GET', path: '/v1/workspaces', summary: 'Search workspaces', who: 'any member', query: '?q=&organizationId=&limit=50&offset=0' },
      { method: 'GET', path: '/v1/organizations/:id/workspaces', summary: 'An organization\'s workspaces', who: 'any member' },
      { method: 'POST', path: '/v1/organizations/:id/workspaces', summary: 'Create a workspace', who: 'org owner', body: { name: 'Sales' } },
      { method: 'GET', path: '/v1/workspaces/:id', summary: 'One workspace', who: 'workspace member' },
      { method: 'PATCH', path: '/v1/workspaces/:id', summary: 'Rename a workspace', who: 'workspace owner', body: { name: 'Sales EU' } },
      { method: 'DELETE', path: '/v1/workspaces/:id', summary: 'Delete a workspace', who: 'workspace owner' },
      { method: 'GET', path: '/v1/workspaces/:id/members', summary: 'Members and their roles', who: 'workspace member' },
      { method: 'PUT', path: '/v1/workspaces/:id/members/:user', summary: 'Give a user a role', who: 'workspace owner', body: { role: 'viewer' } },
      { method: 'DELETE', path: '/v1/workspaces/:id/members/:user', summary: 'Remove a member', who: 'workspace owner' },
      { method: 'GET', path: '/v1/workspaces/:id/invitations', summary: 'Pending invitations by e-mail', who: 'workspace owner' },
      { method: 'POST', path: '/v1/workspaces/:id/invitations', summary: 'Invite an e-mail with a role', who: 'workspace owner', body: { email: 'bia@example.com', role: 'viewer' } },
      { method: 'DELETE', path: '/v1/invitations/:id', summary: 'Withdraw a pending invitation', who: 'workspace owner' },
      { method: 'GET', path: '/v1/workspaces/:id/connections', summary: 'Connections released to the workspace', who: 'workspace member' },
      { method: 'PUT', path: '/v1/workspaces/:id/connections/:name', summary: 'Release a connection to the workspace', who: 'org owner' },
      { method: 'DELETE', path: '/v1/workspaces/:id/connections/:name', summary: 'Withdraw a connection', who: 'org owner' },
    ],
  },
  {
    key: 'roles',
    title: 'Roles',
    description: 'What an organization\'s rules can grant: permissions and data restrictions.',
    endpoints: [
      { method: 'GET', path: '/v1/organizations/:id/roles', summary: 'An organization\'s roles', who: 'any member' },
      {
        method: 'POST', path: '/v1/organizations/:id/roles', summary: 'Create a role', who: 'org owner', body: { name: 'finance', permissions: ['view', 'query'], restrictions: { rowFilters: [], blockedMembers: [] } },
      },
      { method: 'GET', path: '/v1/roles/:id', summary: 'One role', who: 'any member' },
      { method: 'PATCH', path: '/v1/roles/:id', summary: 'Edit a role (reaches every rule with it)', who: 'org owner', body: { permissions: ['view', 'query', 'read_objects'] } },
      { method: 'DELETE', path: '/v1/roles/:id', summary: 'Delete a role no rule uses', who: 'org owner' },
    ],
  },
  {
    key: 'rules',
    title: 'Rules',
    description: 'A named role in a workspace, and its members.',
    endpoints: [
      { method: 'GET', path: '/v1/rules', summary: 'Search rules', who: 'any member', query: '?q=&organizationId=&workspaceId=&limit=50&offset=0' },
      { method: 'GET', path: '/v1/workspaces/:id/rules', summary: 'A workspace\'s rules', who: 'workspace member' },
      {
        method: 'POST', path: '/v1/workspaces/:id/rules', summary: 'Create a rule, on the workspace or one of its folders (folderId)', who: 'workspace owner, manage on the folder', body: { description: 'Analysts', type: 'analytics', role: 'viewer' },
      },
      { method: 'GET', path: '/v1/rules/:id', summary: 'One rule', who: 'workspace member' },
      {
        method: 'PATCH', path: '/v1/rules/:id', summary: 'Edit a rule, move it to another workspace, or set its folder (folderId)', who: 'workspace owner, manage on the folder', body: { description: 'Analysts (EU)' },
      },
      { method: 'DELETE', path: '/v1/rules/:id', summary: 'Delete a rule', who: 'workspace owner' },
      { method: 'GET', path: '/v1/rules/:id/members', summary: 'A rule\'s members', who: 'workspace member' },
      { method: 'PUT', path: '/v1/rules/:id/members/:user', summary: 'Add a user to a rule', who: 'workspace owner' },
      { method: 'DELETE', path: '/v1/rules/:id/members/:user', summary: 'Remove a user from a rule', who: 'workspace owner' },
    ],
  },
  {
    key: 'groups',
    title: 'Groups',
    description: 'Users of an organization placed in its rules together.',
    endpoints: [
      { method: 'GET', path: '/v1/groups', summary: 'Search groups', who: 'any member', query: '?q=&organizationId=&limit=50&offset=0' },
      { method: 'GET', path: '/v1/organizations/:id/groups', summary: 'An organization\'s groups', who: 'any member' },
      { method: 'POST', path: '/v1/organizations/:id/groups', summary: 'Create a group', who: 'org owner', body: { name: 'Finance team' } },
      { method: 'GET', path: '/v1/groups/:id', summary: 'One group, with its counts', who: 'any member' },
      { method: 'PATCH', path: '/v1/groups/:id', summary: 'Rename a group', who: 'org owner', body: { name: 'Finance' } },
      { method: 'DELETE', path: '/v1/groups/:id', summary: 'Delete a group that is in no rule', who: 'org owner' },
      { method: 'GET', path: '/v1/groups/:id/members', summary: 'A group\'s members', who: 'any member' },
      { method: 'PUT', path: '/v1/groups/:id/members/:user', summary: 'Add a user to a group', who: 'org owner' },
      { method: 'DELETE', path: '/v1/groups/:id/members/:user', summary: 'Remove a user from a group', who: 'org owner' },
      { method: 'GET', path: '/v1/groups/:id/rules', summary: 'The rules a group is in', who: 'any member' },
      { method: 'PUT', path: '/v1/groups/:id/rules/:rule', summary: 'Put a group in a rule', who: 'org owner' },
      { method: 'DELETE', path: '/v1/groups/:id/rules/:rule', summary: 'Take a group out of a rule', who: 'org owner' },
    ],
  },
  {
    key: 'objects',
    title: 'Workspace objects',
    description: 'Documents a workspace keeps (dashboards, saved queries...), with versions, at its root or in folders.',
    endpoints: [
      { method: 'GET', path: '/v1/workspaces/:id/objects', summary: 'The workspace\'s objects the caller reads, each with its folderId and canWrite', who: 'view (lists what read_objects or a folder rule reaches)', query: '?type=dashboard' },
      {
        method: 'POST', path: '/v1/workspaces/:id/objects', summary: 'Create an object, at the root or in a folder (folderId)', who: 'write_objects, or write on the folder', body: { type: 'dashboard', name: 'Sales', contentType: 'application/json', content: '{}' },
      },
      { method: 'GET', path: '/v1/objects/:id', summary: 'One object', who: 'read_objects' },
      {
        method: 'PUT', path: '/v1/objects/:id', summary: 'Replace an object (with the version read)', who: 'write_objects', body: { content: '{}', version: 1 },
      },
      { method: 'DELETE', path: '/v1/objects/:id', summary: 'Delete an object', who: 'write_objects' },
      {
        method: 'PUT', path: '/v1/objects/:id/folder', summary: 'Move an object into a folder of its workspace, or to the root (null)', who: 'write on the object and on the destination', body: { folderId: '<folder id>' },
      },
    ],
  },
  {
    key: 'forms',
    title: 'Forms',
    description: 'A form is a workspace object of type form (create, list, move and delete it as above). '
      + 'Its elements run on its connection from the form as saved: the request carries values only, bound as parameters.',
    endpoints: [
      { method: 'GET', path: '/v1/workspaces/:id/form-connections', summary: 'The connections of the workspace\'s organization a form may use (as the Data Model lists them)', who: 'view' },
      { method: 'GET', path: '/v1/workspaces/:id/connections/:name/tables', summary: 'A connection of the workspace\'s organization: its tables and columns, and whether forms write to it', who: 'query' },
      {
        method: 'POST', path: '/v1/forms/:id/run', summary: 'Run an element of a form: insert, update or delete a row (a button, a table\'s delete), read a table\'s rows (select, with search) or a field\'s options', who: 'read on the form; query (select, options) or write_data (insert, update, delete)', body: { element: 'save', values: { name: 'Ana', age: 30 } },
      },
    ],
  },
  {
    key: 'pipelines',
    title: 'Pipelines',
    description: 'Data Pipelines: pipelines of components (sources, transformations, destinations, streaming) '
      + 'in the workspace of X-Cube-Workspace. Run one by its id and follow the run by its id; every action of the editor and the monitor is here.',
    endpoints: [
      { method: 'GET', path: '/v1/pipelines', summary: 'The workspace\'s pipelines, with their last runs and schedule', who: 'view' },
      {
        method: 'POST',
        path: '/v1/pipelines',
        summary: 'Create a pipeline',
        who: 'write_objects',
        body: {
          name: 'Daily orders to Parquet',
          description: '',
          mode: 'batch',
          definition: {
            version: 1,
            mode: 'batch',
            nodes: [
              {
                id: 'n1', type: 'source.storage', name: 'Orders CSV', position: { x: 40, y: 40 }, config: { path: 'public/raw/orders.csv', format: 'csv' },
              },
              {
                id: 'n2', type: 'sink.storage', name: 'Orders Parquet', position: { x: 260, y: 40 }, config: { folder: 'public/lake', fileName: 'orders', format: 'parquet', mode: 'overwrite' },
              },
            ],
            edges: [{
              id: 'e1', from: 'n1', fromPort: 'out', to: 'n2', toPort: 'in',
            }],
            settings: {},
            streaming: {},
            parameters: [],
          },
        },
      },
      { method: 'GET', path: '/v1/pipelines/components', summary: 'The component types: category, input and output ports', who: 'view' },
      { method: 'GET', path: '/v1/pipeline-components', summary: 'The custom components of the workspace: ports, parameters and version', who: 'view' },
      {
        method: 'POST', path: '/v1/pipelines/validate', summary: 'Check a definition: the problems, per component', who: 'view', body: { definition: { version: 1, mode: 'batch', nodes: [], edges: [] } },
      },
      {
        method: 'POST',
        path: '/v1/pipelines/preview',
        summary: 'The first rows a component of a definition puts out (only what feeds it runs)',
        who: 'execute, and access to what its sources read',
        body: {
          definition: {
            version: 1,
            mode: 'batch',
            nodes: [{
              id: 'n1', type: 'source.generator', name: 'Numbers', position: { x: 0, y: 0 }, config: { rows: 10 },
            }],
            edges: [],
          },
          node: 'n1',
          limit: 100,
        },
      },
      {
        method: 'POST', path: '/v1/pipelines/import', summary: 'Create a pipeline from an export: JSON (as below) or XML with Content-Type: application/xml', who: 'write_objects', body: {
          name: 'Imported', description: '', definition: { version: 1, mode: 'batch', nodes: [], edges: [] },
        },
      },
      { method: 'GET', path: '/v1/pipelines/:id', summary: 'One pipeline with its definition and version', who: 'view' },
      {
        method: 'PUT', path: '/v1/pipelines/:id', summary: 'Save a pipeline (409 if expectedVersion is not the current version)', who: 'write_objects', body: {
          name: 'Daily orders to Parquet', description: '', definition: { version: 1, mode: 'batch', nodes: [], edges: [] }, expectedVersion: 1,
        },
      },
      { method: 'DELETE', path: '/v1/pipelines/:id', summary: 'Delete a pipeline with its runs and schedule', who: 'write_objects' },
      { method: 'POST', path: '/v1/pipelines/:id/duplicate', summary: 'Copy a pipeline (without its schedule)', who: 'write_objects' },
      {
        method: 'GET', path: '/v1/pipelines/:id/export', summary: 'Export a pipeline as XML or JSON', who: 'view', query: '?format=xml',
      },
      {
        method: 'PUT', path: '/v1/pipelines/:id/schedule', summary: 'Schedule a pipeline (runs as the caller)', who: 'write_objects and execute', body: {
          kind: 'daily', at: '02:00', timezone: 'UTC', enabled: true,
        },
      },
      { method: 'DELETE', path: '/v1/pipelines/:id/schedule', summary: 'Remove a pipeline\'s schedule', who: 'write_objects and execute' },
      {
        method: 'POST', path: '/v1/pipelines/:id/runs', summary: 'Run a pipeline: answers 202 with runId, status and statusUrl (wait: true answers when it ends)', who: 'execute', body: { params: {}, wait: false },
      },
      {
        method: 'GET', path: '/v1/pipelines/:id/runs', summary: 'A pipeline\'s runs, newest first', who: 'view', query: '?limit=50',
      },
      {
        method: 'GET', path: '/v1/pipeline-runs', summary: 'The workspace\'s runs, filtered', who: 'view', query: '?status=&pipeline=&trigger=&limit=100&before=',
      },
      {
        method: 'GET', path: '/v1/pipeline-runs/stats', summary: 'Run statistics: totals by status, success rate, rows written, runs per day', who: 'view', query: '?days=14',
      },
      { method: 'GET', path: '/v1/pipeline-runs/:runId', summary: 'The status of a run: rows, metrics per component, logs, outputs, error', who: 'view' },
      { method: 'POST', path: '/v1/pipeline-runs/:runId/cancel', summary: 'Cancel (or stop, for streaming) a run', who: 'execute' },
    ],
  },
  {
    key: 'folders',
    title: 'Folders',
    description: 'Folders and subfolders of a workspace\'s objects, each holding one kind (dashboards and forms keep their own). An open folder inherits its parent\'s access; '
      + 'a restricted one is seen only by its rules\' members and the workspace\'s managers.',
    endpoints: [
      { method: 'GET', path: '/v1/workspaces/:id/folders', summary: 'The workspace\'s folders the caller reads (of one kind: dashboard, form...), with canWrite and canManage', who: 'view', query: '?kind=form' },
      {
        method: 'POST', path: '/v1/workspaces/:id/folders', summary: 'Create a folder of a kind (the type of the objects it holds, dashboard by default; a subfolder has its parent\'s kind; restricted needs manage)', who: 'write_objects (root), write on the parent', body: { name: 'Sales', parentId: null, restricted: false, kind: 'dashboard' },
      },
      {
        method: 'PATCH', path: '/v1/folders/:id', summary: 'Rename, restrict or open, or move a folder (parentId, null = the root)', who: 'write (name), manage (restricted, move)', body: { name: 'Sales EU' },
      },
      { method: 'DELETE', path: '/v1/folders/:id', summary: 'Delete an empty folder and its rules', who: 'manage on the folder' },
    ],
  },
  {
    key: 'storage',
    title: 'Storage',
    description: 'Files of a workspace, kept in the embedded Apache Ozone. Every workspace has a public folder (whoever views the organization reads it) and a private one (the workspace only); '
      + 'their subfolders are folders of kind storage (the Folders endpoints, ?kind=storage), reached through the roles\' read_files and write_files and the workspace\'s or folder\'s rules.',
    endpoints: [
      { method: 'GET', path: '/v1/folders/:id/files', summary: 'The files of a storage folder: name, size, modified', who: 'read_files on the folder' },
      { method: 'PUT', path: '/v1/folders/:id/files/:name', summary: 'Upload a file (the raw bytes as the body; its Content-Type is kept), replacing one of the same name', who: 'write_files on the folder' },
      { method: 'GET', path: '/v1/folders/:id/files/:name', summary: 'Download a file', who: 'read_files on the folder' },
      {
        method: 'PATCH', path: '/v1/folders/:id/files/:name', summary: 'Rename a file and/or move it to another storage folder of the workspace', who: 'write_files on both folders', body: { name: 'report-2026.pdf', folderId: '<folder id>' },
      },
      { method: 'DELETE', path: '/v1/folders/:id/files/:name', summary: 'Delete a file', who: 'write_files on the folder' },
      { method: 'GET', path: '/v1/storage/overview', summary: 'Per workspace you view, the files, size and folders of the storage folders you read; with q, the files whose name holds it (at most 100)', who: 'anyone signed in', query: '?q=report' },
      { method: 'GET', path: '/v1/storage/monitor', summary: 'The embedded Ozone over the last hour: health, capacity, containers, keys, operations per minute, S3 latency, datanodes (only the samples after since, given it)', who: 'platform admins', query: '?since=1796574761443' },
    ],
  },
  {
    key: 'system',
    title: 'System',
    description: 'Health checks and the request context.',
    endpoints: [
      { method: 'GET', path: '/readyz', absolute: true, summary: 'Ready to answer (model loaded, databases reachable)', who: 'anyone' },
      { method: 'GET', path: '/livez', absolute: true, summary: 'The process is alive', who: 'anyone' },
      { method: 'GET', path: '/cube-system/v1/context', absolute: true, summary: 'The security context of the token', who: 'platform admin, Playground token' },
    ],
  },
];

/** `:name` segments of a path, in order. */
export function pathParams(path: string): string[] {
  return [...path.matchAll(/:([A-Za-z]+)/g)].map((m) => m[1]);
}

/** The path with each `:name` replaced by its (encoded) value; empty ones stay `:name`. */
export function fillPath(path: string, values: Record<string, string>): string {
  return path.replace(/:([A-Za-z]+)/g, (whole, name) => (
    values[name] ? encodeURIComponent(values[name]) : whole
  ));
}

/** The sections whose endpoints match `q` (method, path, summary or who), with only those. */
export function filterSections(sections: Section[], q: string): Section[] {
  const term = q.trim().toLowerCase();
  if (!term) {
    return sections;
  }
  return sections
    .map((s) => ({
      ...s,
      endpoints: s.endpoints.filter((e) => [e.method, e.path, e.summary, e.who, s.title]
        .some((text) => text.toLowerCase().includes(term))),
    }))
    .filter((s) => s.endpoints.length);
}

export const endpointKey = (e: Endpoint) => `${e.method} ${e.absolute ? '' : '~'}${e.path}`;
