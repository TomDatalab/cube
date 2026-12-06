# Forms (Data Explorer)

## Intent

Forms that capture data into the organization's databases, built like Dashboards: listed under
Data Explorer › Forms, below Dashboards, laid out on a grid from a side palette, kept in folders
with the same RBAC limits, exported and imported, and every part reachable through the API. A form
is bound to one of the connections released to its workspace (not to cubes); its fields map to a
table's columns, and its buttons run configured actions (send to the database, update, delete,
clear, refresh, open a URL).

The user handed over the how ("pode seguir direto com uma proposta").

## Decisions (my calls)

- **Who fills a form:** signed-in users with access to it. Public links are out of scope for now.
- **Storage:** an object of type `form` in the workspace objects API (`application/json`), like a
  dashboard: same folders, restricted folders, rules, `canWrite`, versions. No server change is
  needed for storing.
- **Writes happen only on the server, from the saved form.** The browser sends the form id, the
  action id and the field values; the server reads the form, builds the statement from the action's
  table and column mapping, quotes identifiers with the connection's driver and binds the values
  as parameters. The browser never sends SQL.
- **Permissions:**
  - designing a form: `write` on the object (as dashboards);
  - opening one: `read` on the object;
  - reading table rows / search: `query` on the connection (released to the workspace);
  - insert / update / delete: a new workspace permission **`write_data`**, granted by the built-in
    owner and editor roles (and to rules whose role has it). The organizations' existing default
    owner and editor roles get it through an idempotent startup migration.
- **Drivers:** writes only on connections whose driver binds parameters (or writes literals
  safely: SAP ASE/IQ, Teradata); others (files, APIs, object stores) are read-only for forms.
- **Export/import:** XML like dashboards (`<form>` root), images embedded.

## API

- `GET /v1/workspaces/{id}/connections/{name}/tables`: the connection's schema → table → columns
  (`query` on the connection), for the designer.
- `POST /v1/forms/{id}/run` `{element, operation?, values, key, search}`: runs an element of the
  saved form. Kinds:
  - `insert` (values of the mapped fields into the action's table);
  - `update` (mapped fields, where the key columns equal `key`);
  - `delete` (where the key columns equal `key`; table elements' row delete);
  - `select` (a table element's rows: its columns, optional `search` on its search columns
    (`LIKE`, OR'd), capped at 500 with `LIMIT`, `TOP` or `FETCH FIRST` by dialect);
  - `options` (a select/radio/multiselect fed by a table: `DISTINCT` value and label columns).
  Answers `{operation, ok}` or `{operation, columns, rows, truncated, options?}`.
- Forms themselves: the objects API with `type=form` (create, list, get, update, delete, move).

## Form definition (content JSON)

`{schema: 1, connection, items: [{id, kind, layout:{x,y,w,h}, label, ...}]}`. Kinds:

- inputs: `text`, `textarea`, `number`, `email`, `date`, `datetime`, `checkbox`, `toggle`,
  `select`, `radio`, `hidden` — each with `column` (the mapped column), `required`, `placeholder`,
  `default`, `min`/`max`/`pattern`, `options` (static, or from a table column);
- display: `heading`, `text`, `image`, `divider`;
- data: `table` (a table's rows with chosen columns, row delete and row pick), `search` (a text box
  with a search button that filters a table element);
- `button` with `action`: `{kind: insert|update|delete|clear|refresh|url, table, key[], then}`.

## Playground

- Data Explorer › Forms (`/explorer/forms/:id?`): the Dashboards page made generic over an object
  kind (`objectKinds.tsx`), so workspaces, folders, restricted folders, moving, menus, views and
  XML import behave exactly alike. Folders are shared by both kinds (a folder holding dashboards is
  not empty in the Forms view either).
- The designer (`FormEditor.tsx`): a 12-column grid like a dashboard's; the Components pane
  (palette by group, then the selected item's properties) and the Data pane (the connection, its
  tables; a column dragged or double-clicked becomes a field mapped to it, a table's + adds a data
  table). A banner lists what the setup lacks. Preview (`FormRunner.tsx`) fills the saved form; a
  viewer opens a form straight in fill mode.
- Roles: `write_data` is listed among the permissions a role grants ("Write data (forms)").

## Out of scope

Public (anonymous) forms, file uploads into the database, multi-step wizards, conditional logic.
