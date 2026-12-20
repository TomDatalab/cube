# Settings page and workspace scope — design

Approved by the user on 2026-12-20 ("opção A"; "pode seguir com a implementação").

## Intent
A cleaner main screen: administration moves out of the sidebar into a settings
page behind a gear icon, and the workspace picked in the top bar filters every
content page.

## Decisions
1. **Settings page (gear).**
   - A gear icon at the top right, platform admins only.
   - It opens `/settings`, with its own left menu: Organizations, Workspaces, Roles, Rules, Groups, Users. These are the same screens as before.
   - The sidebar loses its Administration section.
   - `/admin/*` redirects to `/settings/*`.
   - Server Monitor and Data Source stay in the sidebar.
2. **Animated workspace dropdown.**
   - The antd Select becomes a button showing the current workspace.
   - Clicking it opens a popover (fade and zoom) holding a searchable list (cmdk `Command`), grouped by organization, with a check mark on the current one.
   - For admins, each organization starts with "All workspaces", the old "<org> (admin)" scope.
   - Choosing still reloads the page into the new scope.
   - It is built from the components already in the project: popover, command and tw-animate.
3. **Pages that follow the scope (option A).**
   - Data Explorer overview: only the chosen workspace's dashboards and forms.
   - Storage → Files: only the chosen workspace.
   - Data Source: only the connections released to the chosen workspace.
   - With "All workspaces", these pages show the whole organization.
   - Server Monitor and Settings stay global.

## Approaches considered
| Option | What it means | Outcome |
|---|---|---|
| A | Content pages filter; settings stay global | Chosen by the user |
| B | Settings filter too | Rejected: harder to administer several workspaces |

## Non-goals
- No change to what each settings screen does.
- No server change unless a route is missing.
