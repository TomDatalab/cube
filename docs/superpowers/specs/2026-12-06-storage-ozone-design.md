# Storage (Apache Ozone) — design

## Intent
A STORAGE section below DATA EXPLORER where each workspace keeps files, split by
Organization → Workspace like the Data Explorer, backed by an Apache Ozone that
starts with the application. Every workspace has a `public` and a `private`
folder. Every folder and file operation is an API endpoint, checked by RBAC, and
access is controlled with the organization's roles and the workspace's rules.

## Decisions (defaults, user opted out of questions)
- **Ozone:** Docker image `apache/ozone:2.2.1-all-in-one` (SCM, OM, Datanode,
  S3 Gateway, Recon in one container), container `cube-ozone`, volume
  `cube-ozone-data`, S3 at `127.0.0.1:9878`. `start-all.sh` gains a `ozone`
  module started before the server; `stop` stops it.
- **Server ↔ Ozone:** the S3 API (aws-sdk-s3, path-style). Variables:
  `CUBE_STORAGE_ENDPOINT` (unset: storage off, routes answer 503),
  `CUBE_STORAGE_BUCKET` (`cube-storage`, created at start),
  `CUBE_STORAGE_ACCESS_KEY` / `_SECRET_KEY` (any value on a non-secure Ozone),
  `CUBE_STORAGE_MAX_UPLOAD_MB` (`512`).
- **Folders are RBAC folders** (`folders` table, `kind = "storage"`), so the
  folder API (`/v1/workspaces/{id}/folders?kind=storage`, `/v1/folders/{id}`),
  restricted folders and folder-scoped rules work for storage as they do for
  dashboards and forms. Each workspace has two root storage folders, `public`
  and `private`, created with the workspace and, for existing workspaces, at
  start (idempotent). They cannot be renamed, moved or deleted, and no other
  storage folder goes at the root.
- **Keys:** `<workspaceId>/<folderId>/<file name>` in the bucket: renaming or
  moving a folder touches no file.
- **Roles:** two new permissions, `read_files` and `write_files`. Default
  `owner`/`editor` get both, `viewer` gets `read_files` (seeded; existing
  default roles granted once, marker `default_roles_files`).
- **SpiceDB:** `workspace.read_files/write_files`; a storage folder inherits
  them through `inherit_workspace_files` (not the objects permissions), its
  scoped rules sit in `file_rule` (their role's `read_files`/`write_files`);
  `public` also has `organization`, so whoever views the organization reads it.
  `private` is the workspace's only. A restricted subfolder inherits nothing.
- **Files API** (all under RBAC; 404 for a folder the caller cannot read):
  - `GET /v1/folders/{id}/files` → `{files:[{name,size,modified,contentType}]}` — `read`
  - `PUT /v1/folders/{id}/files/{name}` (raw body, `Content-Type` kept) → 201 — `write`
  - `GET /v1/folders/{id}/files/{name}` → the bytes, `Content-Disposition` — `read`
  - `PATCH /v1/folders/{id}/files/{name}` `{name?, folderId?}` → rename/move — `write` on both
  - `DELETE /v1/folders/{id}/files/{name}` → 204 — `write`
  - Deleting a storage folder that still has files: 409 "The folder is not empty".
- **Playground:** STORAGE section with a Files page: tree Organization →
  Workspace → public/private → subfolders; file list with upload (button and
  drop), download, rename, delete, new folder, and the folder access dialog
  (rules) the Data Explorer uses. Roles editor lists the two new permissions.
  The API page lists the new endpoints.

## Non-goals
Versioning, sharing links outside RBAC, quotas, Ozone security (Kerberos).
