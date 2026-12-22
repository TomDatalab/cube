import {
  ApartmentOutlined,
  ApiOutlined,
  AppstoreOutlined,
  BuildOutlined,
  CaretRightOutlined,
  CloudServerOutlined,
  CodeOutlined,
  CompassOutlined,
  ConsoleSqlOutlined,
  DashboardOutlined,
  DatabaseOutlined,
  DeploymentUnitOutlined,
  DownOutlined,
  FolderOpenOutlined,
  IdcardOutlined,
  FormOutlined,
  LayoutOutlined,
  LeftOutlined,
  LineChartOutlined,
  NodeIndexOutlined,
  RightOutlined,
  SettingOutlined,
  TeamOutlined,
  UsergroupAddOutlined,
} from '@ant-design/icons';
import { ReactNode, useEffect, useState } from 'react';
import { useMediaQuery } from 'react-responsive';
import { Link, useHistory } from 'react-router-dom';
import styled, { css } from 'styled-components';

import { useRbac } from '../../hooks';
import {
  ADMIN_SECTIONS, AdminSection, adminPath, SETTINGS_API_PATH, SETTINGS_PATH,
} from '../../pages/Admin/sections';

// The bossa-arq-dashboard sidebar: 196px open, 64px collapsed.
const OPEN = 196;
const COLLAPSED = 64;
const STORAGE_KEY = 'playground:sidebar-collapsed';

// The sidebar's sections: a divider standing in for a group's own row.
export type Section = 'engineering' | 'explorer' | 'storage';

export const SECTION_LABELS: Record<Section, string> = {
  engineering: 'Data Engineering',
  explorer: 'Data Explorer',
  storage: 'Storage',
};

export type NavPage = {
  path: string;
  label: string;
  icon: ReactNode;
  // Platform admins only (with RBAC on).
  admin?: boolean;
  // Platform admins and organization owners (with RBAC on).
  model?: boolean;
  // Shown under its divider (ADMINISTRATION, DATA EXPLORER), which opens
  // and closes the group's pages.
  section?: Section;
  // A group: the row opens and closes them instead of being a page itself.
  children?: NavPage[];
};

// Typed by section, so a new Admin page cannot go without an icon.
export const ADMIN_ICONS: Record<AdminSection, ReactNode> = {
  organizations: <ApartmentOutlined />,
  workspaces: <AppstoreOutlined />,
  roles: <IdcardOutlined />,
  rules: <NodeIndexOutlined />,
  groups: <UsergroupAddOutlined />,
  users: <TeamOutlined />,
};

export const NAV_PAGES: NavPage[] = [
  { path: '/dashboard', label: 'Server Monitor', icon: <DashboardOutlined />, admin: true },
  {
    // Not a page: the section's key. Its pages have their own paths.
    path: '/data-engineering',
    label: 'Data Engineering',
    icon: <BuildOutlined />,
    section: 'engineering',
    children: [
      // The connections first: the model is built on them.
      // Platform admins, and organization owners for their own organizations.
      { path: '/data-sources', label: 'Data Source', icon: <DatabaseOutlined />, model: true },
      { path: '/schema', label: 'Data Model', icon: <ApiOutlined />, model: true },
      // pipelines that move and prepare the data, their runs and their monitor
      { path: '/pipelines', label: 'Data Pipelines', icon: <DeploymentUnitOutlined /> },
    ],
  },
  {
    path: '/explorer',
    label: 'Data Explorer',
    icon: <CompassOutlined />,
    section: 'explorer',
    children: [
      { path: '/explorer/dashboards', label: 'Dashboards', icon: <LayoutOutlined /> },
      { path: '/explorer/forms', label: 'Forms', icon: <FormOutlined /> },
      // the cubes and, beside each connection, its SQL runner
      { path: '/explorer/playground', label: 'Playground', icon: <CaretRightOutlined /> },
      // SELECTs on any connection of the organization, saved as they are written
      { path: '/explorer/playground/sql', label: 'SQL Runner', icon: <ConsoleSqlOutlined /> },
    ],
  },
  {
    path: '/storage',
    label: 'Storage',
    icon: <CloudServerOutlined />,
    section: 'storage',
    children: [
      { path: '/storage', label: 'Monitor', icon: <LineChartOutlined />, admin: true },
      { path: '/storage/files', label: 'Files', icon: <FolderOpenOutlined /> },
    ],
  },
];

// The Settings page: opened by the gear of the top bar, not listed in the
// sidebar; its sections are in its own menu. Known here for the page title.
export const SETTINGS_PAGE: NavPage = {
  path: SETTINGS_PATH,
  label: 'Settings',
  icon: <SettingOutlined />,
  children: [
    ...ADMIN_SECTIONS.map((s) => ({
      path: adminPath(s.key),
      label: s.label,
      icon: ADMIN_ICONS[s.key],
      admin: true,
    })),
    { path: SETTINGS_API_PATH, label: 'API', icon: <CodeOutlined /> },
  ],
};

const within = (pathname: string, path: string) => pathname === path || pathname.startsWith(`${path}/`);

// The pages a path is in, outermost first: /admin/users gives Admin, Users;
// /explorer/playground?query=... and /schema/x count as the Playground and /schema.
export function pageTrail(pathname: string): NavPage[] {
  // A group is found by its path, or (Data Engineering) by its pages'.
  const page = [...NAV_PAGES, SETTINGS_PAGE].find((p) => within(pathname, p.path)
    || p.children?.some((c) => within(pathname, c.path)));
  if (!page) {
    return [];
  }
  // The most specific child: /storage/files is Files, not the Monitor at /storage.
  const child = page.children
    ?.filter((c) => within(pathname, c.path))
    .reduce<NavPage | undefined>((best, c) => (best && best.path.length >= c.path.length ? best : c), undefined);
  return child ? [page, child] : [page];
}

// The innermost page of a path.
export function pageFor(pathname: string): NavPage | undefined {
  const trail = pageTrail(pathname);
  return trail[trail.length - 1];
}

function readCollapsed(): boolean {
  try {
    return window.localStorage.getItem(STORAGE_KEY) === 'true';
  } catch {
    return false;
  }
}

function saveCollapsed(value: boolean) {
  try {
    window.localStorage.setItem(STORAGE_KEY, String(value));
  } catch {
    // Storage unavailable: the choice lasts until the page reloads.
  }
}

const Aside = styled.aside<{ $collapsed: boolean }>`
  position: sticky;
  top: 0;
  height: 100vh;
  width: ${(props) => (props.$collapsed ? COLLAPSED : OPEN)}px;
  flex: none;
  overflow-x: hidden;
  overflow-y: auto;
  padding: 0 12px;
  background: var(--pg-nav);
  color: var(--pg-nav-text);
  border-right: 1px solid var(--pg-nav-border);
  z-index: 10;
`;

const Brand = styled.div<{ $collapsed: boolean }>`
  display: flex;
  align-items: center;
  justify-content: space-between;
  height: 44px;
  margin: 0 2px 2px;

  ${(props) => props.$collapsed && `
    flex-direction: column;
    justify-content: center;
    height: 72px;
    gap: 4px;
  `}
`;

// Collapsed, only the mark at the logo's left edge shows.
const Logo = styled.span<{ $collapsed: boolean }>`
  display: block;
  overflow: hidden;
  width: ${(props) => (props.$collapsed ? '24px' : 'auto')};
  padding-left: ${(props) => (props.$collapsed ? '0' : '4px')};

  img {
    display: block;
    height: 22px;
    width: auto;
    max-width: none;
  }

  /* The sidebar is light in the light theme and dark in the dark one: the
     logo whose lettering shows on it. */
  img.pg-logo-on-dark {
    display: none;
  }

  :root[data-theme='dark'] & img.pg-logo-on-light {
    display: none;
  }

  :root[data-theme='dark'] & img.pg-logo-on-dark {
    display: block;
  }
`;

const CollapseButton = styled.button`
  display: grid;
  place-items: center;
  flex: none;
  width: 24px;
  height: 24px;
  padding: 0;
  border: 1.5px solid var(--pg-nav-text);
  border-radius: 50%;
  background: none;
  color: var(--pg-nav-text);
  font-size: 10px;
  cursor: pointer;

  &:focus-visible {
    outline: 2px solid var(--pg-nav-accent);
    outline-offset: 2px;
  }
`;

type RowProps = {
  // The current page: the primary at 25% with blue text.
  $active: boolean;
  // A group holding the current page: blue text only.
  $current?: boolean;
  $collapsed: boolean;
  // How far the row sits in: 1 inside a group or under the divider.
  $depth?: number;
};

const row = css<RowProps>`
  &&& {
    display: flex;
    align-items: center;
    justify-content: ${(props) => (props.$collapsed ? 'center' : 'flex-start')};
    gap: 10px;
    width: 100%;
    /* A long name wraps onto a second line instead of being cut off. */
    min-height: 30px;
    margin: 3.6px 0;
    padding: ${(props) => (props.$depth && !props.$collapsed ? `5px 5px 5px ${5 + 18 * props.$depth}px` : '5px')};
    border: 0;
    border-radius: 8px;
    white-space: normal;
    line-height: 1.25;
    font: inherit;
    font-size: ${(props) => (props.$depth ? '13px' : '14px')};
    text-align: left;
    cursor: pointer;
    color: ${(props) => (props.$active || props.$current ? 'var(--pg-nav-accent)' : 'var(--pg-nav-text)')};
    background: ${(props) => (props.$active ? 'var(--pg-nav-deep)' : 'transparent')};
  }

  &&&:hover {
    color: ${(props) => (props.$active || props.$current ? 'var(--pg-nav-accent)' : 'var(--pg-nav-text)')};
    background: ${(props) => (props.$active ? 'var(--pg-nav-deep)' : 'var(--pg-nav-hover)')};
  }

  &&&:focus-visible {
    outline: 2px solid var(--pg-nav-accent);
    outline-offset: -2px;
  }

  .anticon {
    flex: none;
    font-size: ${(props) => (props.$depth ? '15px' : '17px')};
  }
`;

const Item = styled(Link)<RowProps>`
  ${row}
`;

const GroupButton = styled.button<RowProps>`
  ${row}
`;

// The group's chevron, turned up when the group is open.
const Chevron = styled(DownOutlined)<{ $open: boolean }>`
  &&& {
    margin-left: auto;
    margin-right: 5px;
    font-size: 11px;
    transform: rotate(${(props) => (props.$open ? '180deg' : '0deg')});
  }
`;

// A section's divider (its icon and name): it opens and closes the section's pages below it.
const Divider = styled.button<{ $collapsed: boolean; $current: boolean }>`
  display: flex;
  width: calc(100% + 24px);
  background: none;
  border-left: 0;
  border-right: 0;
  font: inherit;
  cursor: pointer;
  color: ${(props) => (props.$current ? 'var(--pg-nav-accent)' : 'var(--pg-nav-text)')};

  &:hover {
    background: var(--pg-nav-hover);
  }

  &:focus-visible {
    outline: 2px solid var(--pg-nav-accent);
    outline-offset: -2px;
  }

  align-items: center;
  justify-content: ${(props) => (props.$collapsed ? 'center' : 'flex-start')};
  gap: 8px;
  margin: 7px -12px;
  padding: ${(props) => (props.$collapsed ? '7px 0' : '7px 21px')};
  border-top: 1px solid var(--pg-nav-line);
  border-bottom: 1px solid var(--pg-nav-line);
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.3px;
  white-space: nowrap;

  .divider-icon {
    font-size: ${(props) => (props.$collapsed ? '16px' : '13px')};
  }

  .divider-chevron {
    margin-left: auto;
    font-size: 11px;
    transition: transform 0.15s;
  }

  &[aria-expanded='false'] .divider-chevron {
    transform: rotate(-90deg);
  }
`;

type Props = {
  pathname: string;
};

export function Sidebar({ pathname }: Props) {
  const { session, isAdmin, canModel } = useRbac();
  const history = useHistory();
  // Below a laptop the sidebar stays collapsed, so the page keeps its width.
  const narrow = useMediaQuery({ query: '(max-width: 991px)' });
  const [chosen, setChosen] = useState(readCollapsed);
  const collapsed = narrow || chosen;
  // The groups shown open, by path.
  const [open, setOpen] = useState<Set<string>>(() => new Set());

  useEffect(() => saveCollapsed(chosen), [chosen]);

  const trail = pageTrail(pathname);
  const active = trail[trail.length - 1];

  // Going to a page inside a group opens the group.
  useEffect(() => {
    if (trail.length > 1 && !open.has(trail[0].path)) {
      setOpen(new Set(open).add(trail[0].path));
    }
  }, [pathname]);

  // Whether this user sees a page: admin ones for platform admins, model
  // ones for those who model.
  const sees = (p: NavPage) => (p.model ? canModel : !p.admin || isAdmin);

  const visible = NAV_PAGES.filter((page) => {
    if (page.section === 'engineering') {
      return page.children!.some(sees);
    }
    if (page.section === 'explorer' || page.section === 'storage') {
      // Dashboards are workspace objects: RBAC decides who reads and writes
      // them, so they need a login.
      return session != null;
    }
    if (page.model) {
      return canModel;
    }
    return !page.admin || isAdmin;
  });
  const main = visible.filter((page) => page.section == null);
  const sections = visible.filter((page) => page.section != null);

  function toggle(path: string) {
    const next = new Set(open);
    if (!next.delete(path)) {
      next.add(path);
    }
    setOpen(next);
  }

  // A group's pages this user sees: the admin ones only for platform admins.
  const shown = (pages: NavPage[]) => pages.filter(sees);

  // A section's divider opens and closes its pages; Storage's also takes a
  // platform admin to its monitor (opening the group, never closing it there).
  function onDivider(page: NavPage) {
    if (page.section === 'storage' && isAdmin && pathname !== page.path) {
      if (!open.has(page.path)) {
        setOpen(new Set(open).add(page.path));
      }
      history.push(page.path);
      return;
    }
    toggle(page.path);
  }

  const link = (page: NavPage, depth = 0) => (
    <Item
      key={page.path}
      to={page.path}
      title={page.label}
      aria-current={page === active ? 'page' : undefined}
      $active={page === active}
      $collapsed={collapsed}
      $depth={depth}
    >
      {page.icon}
      {collapsed ? null : <span className="nav-label">{page.label}</span>}
    </Item>
  );

  const item = (page: NavPage, depth = 0) => {
    if (!page.children) {
      return link(page, depth);
    }
    const isOpen = open.has(page.path);
    const listId = `nav-group${page.path.replace(/\//g, '-')}`;
    return (
      <div key={page.path}>
        <GroupButton
          type="button"
          title={page.label}
          aria-expanded={isOpen}
          aria-controls={listId}
          data-testid={`nav-group${page.path.replace(/\//g, '-')}`}
          onClick={() => toggle(page.path)}
          $active={false}
          $current={trail[0] === page}
          $collapsed={collapsed}
          $depth={depth}
        >
          {page.icon}
          {collapsed ? null : <span className="nav-label">{page.label}</span>}
          {collapsed ? null : <Chevron $open={isOpen} />}
        </GroupButton>
        {isOpen ? (
          <div id={listId} role="group" aria-label={page.label}>
            {shown(page.children).map((child) => link(child, depth + 1))}
          </div>
        ) : null}
      </div>
    );
  };

  return (
    <Aside $collapsed={collapsed} data-testid="sidebar">
      <Brand $collapsed={collapsed}>
        <Logo $collapsed={collapsed}>
          <img className="pg-logo-on-light" src="./cube-core-logo-adapted_for_light_bg.svg" alt="Cube" />
          <img className="pg-logo-on-dark" src="./cube-core-logo-adapted_for_dark_bg.svg" alt="Cube" />
        </Logo>
        {narrow ? null : (
          <CollapseButton
            type="button"
            data-testid="sidebar-toggle"
            aria-label={collapsed ? 'Expand sidebar' : 'Collapse sidebar'}
            aria-expanded={!collapsed}
            onClick={() => setChosen(!chosen)}
          >
            {collapsed ? <RightOutlined /> : <LeftOutlined />}
          </CollapseButton>
        )}
      </Brand>

      <nav aria-label="Pages">
        {main.map((page) => item(page))}

        {sections.map((page) => {
          // The divider stands in for the group's own row: closed until
          // opened, or until one of its pages is the current one.
          const isOpen = open.has(page.path);
          const listId = `nav-group${page.path.replace(/\//g, '-')}`;
          return (
            <div key={page.path}>
              <Divider
                type="button"
                title={SECTION_LABELS[page.section!]}
                aria-expanded={isOpen}
                aria-controls={listId}
                data-testid={listId}
                onClick={() => onDivider(page)}
                $collapsed={collapsed}
                $current={trail[0] === page}
              >
                <span className="divider-icon" data-testid={`${listId}-icon`}>
                  {page.icon}
                </span>
                {collapsed ? null : <span>{SECTION_LABELS[page.section!]}</span>}
                {collapsed ? null : <DownOutlined className="divider-chevron" />}
              </Divider>
              {isOpen ? (
                <div id={listId} role="group" aria-label={SECTION_LABELS[page.section!]}>
                  {shown(page.children ?? [page]).map((child) => link(child, 1))}
                </div>
              ) : null}
            </div>
          );
        })}
      </nav>
    </Aside>
  );
}
