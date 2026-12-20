# Settings Page and Workspace Scope Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Move administration behind a gear icon (`/settings`), replace the top-bar workspace Select with an animated searchable dropdown, and make Explorer overview, Storage Files and Data Source follow the chosen scope.

**Architecture:**
- Frontend only (packages/cubejs-playground).
- The scope stays as today: a workspace id, or an admin's organization slug (`shared/auth`).
- A pure `scopeWorkspaces` function filters the workspace lists the pages already load. A hook resolves an organization slug to its id for that filter.

**Tech Stack:** React 18, react-router 5, Tailwind (`tw:` prefix), shadcn `Popover` + `Command` (cmdk), tw-animate-css, vitest.

**Spec:** docs/superpowers/specs/2026-12-20-settings-page-and-workspace-scope-design.md

## Global Constraints
- All UI copy is in English.
- No new dependencies.
- No server change.
- `/admin/*` keeps working by redirecting to `/settings/*`.
- The gear and `/settings` are for platform admins only (`AdminOnly`).
- Server Monitor and Settings are never filtered.
- Choosing a scope reloads the page, as `chooseWorkspace` and `chooseOrganizationScope` already do.

## Review Focus
1. **Workspace that is no longer visible.** The stored workspace is missing from the list → the pages show an empty state, never another workspace's data. Test: `scopeWorkspaces` with an unknown id returns `[]`.
2. **Old links.** `/admin/users?x` → `/settings/users`. Test in `admin-sections.test.ts`.
3. **Organization scope while organizations are still loading.** The slug is not resolved yet → show all of the caller's workspaces, never none. Test: `scopeWorkspaces` with `organizationId: null` and no workspace returns everything.
4. **Search with no matches in the dropdown.** Shows "No workspace found". This is cmdk's `CommandEmpty`; checked in the browser.
5. **Non-admins.** They see no gear and no "All workspaces" rows. Test on `dropdownGroups(…, isAdmin=false)`.

---

### Task 1: Settings route and gear

**Files:**
- Modify: `src/pages/Admin/sections.ts`, `src/pages/Admin/AdminPage.tsx`, `src/index.tsx`, `src/components/Sidebar/Sidebar.tsx`, `src/components/Header/Header.tsx`, `src/pages/Schema/models/ShareDialog.tsx`
- Test: `src/__tests__/admin-sections.test.ts`, plus the sidebar tests that list NAV_PAGES (`grep -l NAV_PAGES src/__tests__`)

**Interfaces:**
- Produces:
  - `SETTINGS_PATH = '/settings'`.
  - `adminPath(section) => '/settings/<section>'`.
  - `adminSectionOf(pathname)` reads the section from either `/settings/x` or `/admin/x`.
  - `legacyAdminRedirect(pathname: string): string`, which turns `/admin/x` into `/settings/x`.

- [ ] Test: `adminPath('users') === '/settings/users'`; `adminSectionOf('/settings/rules') === 'rules'`; `adminSectionOf('/admin/users') === 'users'`; `legacyAdminRedirect('/admin/users') === '/settings/users'`; `legacyAdminRedirect('/admin') === '/settings'`. Run vitest and watch it fail.
- [ ] Implement in `sections.ts`.
- [ ] Routes in `index.tsx`:
  - `/settings` renders `<AdminOnly><AdminPage/></AdminOnly>`.
  - `/admin` renders a `Redirect` to `legacyAdminRedirect(location.pathname)`.
- [ ] `AdminPage`:
  - A left settings menu: a vertical nav of `ADMIN_SECTIONS` links, with the active one highlighted, using the `--pg-*` tokens and `tw:` classes.
  - The page title becomes "Settings", with the section label as the subtitle.
- [ ] Sidebar: remove the `/admin` entry from `NAV_PAGES`. `pageTrail('/settings/users')` must give Settings › Users through a `SETTINGS_PAGE` entry that `pageTrail` knows but the sidebar does not render (`hidden: true`).
- [ ] Header: a gear `IconButton` with `aria-label="Settings"` linking to `/settings`, rendered only when `isAdmin`. It shows as active when the path is under `/settings`.
- [ ] ShareDialog: push `adminPath('organizations')`.
- [ ] Run the full vitest suite and fix the sidebar tests that expected Admin.

### Task 2: Scope filter

**Files:**
- Create: `src/shared/scope.ts`, `src/hooks/scope.ts`
- Test: `src/__tests__/scope.test.ts`

**Interfaces:**
- Produces:
  - `type Scope = { workspace: string | null; organizationId: string | null }`.
  - `scopeWorkspaces<T extends { id: string; organizationId: string }>(list: T[], scope: Scope): T[]`.
  - `useScope(basePath: string): Scope`: the hook maps the organization slug to an id through `adminApi(basePath).organizations()`, and gives `null` until that is resolved.

- [ ] Tests:
  - `scopeWorkspaces(ws, {workspace:'w2', organizationId:null})` returns `[w2]`.
  - An unknown workspace returns `[]`.
  - `{workspace:null, organizationId:'o1'}` returns only o1's workspaces.
  - `{null, null}` returns everything.
- [ ] Implement, then run the tests.

### Task 3: Pages follow the scope

**Files:**
- Modify: `src/pages/Explorer/DashboardsPage.tsx` (the `workspaces` given to the tree and to `ExplorerOverview`), `src/pages/Storage/StoragePage.tsx` (the same), `src/pages/DataSources/DataSourcesPage.tsx`
- Test: `src/__tests__/data-source-sections.test.ts`

**Interfaces:**
- Consumes: `useScope`, `scopeWorkspaces`.
- Produces: `scopeDataSources<T extends {name:string; organization?:{id:string}|null}>(list: T[], scope: Scope, released: string[] | null): T[]`.
  - Workspace scope: keep only `released` names. While `released` is `null` (loading), return `[]`.
  - Organization scope: keep that organization's data sources.
  - No scope: keep everything.

- [ ] Write the tests for `scopeDataSources` with exactly those three cases, plus the loading case. Watch them fail.
- [ ] Implement in `src/pages/DataSources/sections.ts`.
- [ ] DataSourcesPage:
  - With a workspace, load `GET /v1/workspaces/:id/connections` (the `names` of the released connections) and pass the result through `scopeDataSources`.
  - In workspace scope, filter the organization sections to the workspace's organization.
- [ ] DashboardsPage and StoragePage: `const shown = useMemo(() => workspaces && scopeWorkspaces(workspaces, scope), …)`, used everywhere the `workspaces` list was rendered. With exactly one workspace shown, open it directly (`setSelectedWs`).
- [ ] Run the full vitest suite.

### Task 4: Animated workspace dropdown

**Files:**
- Modify: `src/components/Header/WorkspaceSelector.tsx`, `src/components/Header/workspaceChoice.ts`
- Test: `src/__tests__/workspace-choice.test.ts`

**Interfaces:**
- Produces: `dropdownGroups(workspaces: {value,label,organization:string}[], organizations: {slug,name}[], isAdmin: boolean): {organization: string; allValue: string | null; items: {value,label}[]}[]`. The groups are sorted by organization name. `allValue` is the organization's slug for admins and `null` otherwise.

- [ ] Tests:
  - Admin: each group has `allValue === slug`.
  - Non-admin: `allValue === null`.
  - Groups are sorted by name.
  - Workspaces are listed under their organization.
- [ ] Implement `dropdownGroups`.
- [ ] Replace the antd `Select`:
  - A `Popover` trigger button showing the organization name over the workspace name (or "All workspaces"), with a chevron that rotates when open.
  - The `PopoverContent` animates in with tw-animate (`data-[state=open]:animate-in fade-in-0 zoom-in-95`).
  - Inside: `Command` with `CommandInput` (server search, debounced as today), `CommandEmpty` "No workspace found", one `CommandGroup` per organization, an "All workspaces" item when `allValue` is set, and a `Check` icon on the current item.
  - Keep `data-testid="workspace-selector"`.
  - Keep the loading and error states.
- [ ] Run the full vitest suite and the typecheck, build, deploy with a backup, and check it in the browser (light and dark).
