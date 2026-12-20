// The Settings page, behind the gear of the top bar: the administration
// (platform admins) and the API reference (everyone who had it).
export const SETTINGS_PATH = '/settings';
export const SETTINGS_API_PATH = `${SETTINGS_PATH}/api`;

// Its sections, each at /settings/<key>, listed in its own menu.
export const ADMIN_SECTIONS = [
  { key: 'organizations', label: 'Organizations' },
  { key: 'workspaces', label: 'Workspaces' },
  { key: 'roles', label: 'Roles' },
  { key: 'rules', label: 'Rules' },
  { key: 'groups', label: 'Groups' },
  { key: 'users', label: 'Users' },
] as const;

export type AdminSection = typeof ADMIN_SECTIONS[number]['key'];

export const adminPath = (section: AdminSection) => `${SETTINGS_PATH}/${section}`;

export type SettingsEntry = { key: AdminSection | 'api'; label: string; path: string };

// The Settings menu a user gets: the administration for platform admins,
// then the API.
export function settingsMenu(isAdmin: boolean): SettingsEntry[] {
  return [
    ...(isAdmin ? ADMIN_SECTIONS.map((s) => ({ key: s.key, label: s.label, path: adminPath(s.key) })) : []),
    { key: 'api', label: 'API', path: SETTINGS_API_PATH },
  ];
}

// Where an old /admin address (in saved links) now is.
export function legacyAdminRedirect(pathname: string): string {
  return pathname.replace(/^\/admin/, SETTINGS_PATH);
}

// The section a path shows (under /settings, or an old /admin path);
// the page alone and unknown sections show the first.
export function adminSectionOf(pathname: string): AdminSection {
  const key = pathname.split('/')[2];
  return ADMIN_SECTIONS.find((section) => section.key === key)?.key ?? ADMIN_SECTIONS[0].key;
}
