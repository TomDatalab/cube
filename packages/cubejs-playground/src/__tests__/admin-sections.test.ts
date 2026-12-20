import { describe, expect, it } from 'vitest';

import {
  adminPath, adminSectionOf, legacyAdminRedirect, SETTINGS_API_PATH, SETTINGS_PATH, settingsMenu,
} from '../pages/Admin/sections';

describe('admin sections', () => {
  it('reads the section of a path, the first one by default', () => {
    expect(adminSectionOf('/admin/users')).toBe('users');
    expect(adminSectionOf('/admin/workspaces')).toBe('workspaces');
    expect(adminSectionOf('/admin/rules')).toBe('rules');
    expect(adminSectionOf('/admin/roles')).toBe('roles');
    expect(adminSectionOf('/admin/groups')).toBe('groups');
    expect(adminSectionOf('/admin')).toBe('organizations');
    expect(adminSectionOf('/admin/nope')).toBe('organizations');
    expect(adminSectionOf('/settings/rules')).toBe('rules');
    expect(adminSectionOf('/settings')).toBe('organizations');
    expect(adminPath('users')).toBe('/settings/users');
    expect(SETTINGS_PATH).toBe('/settings');
  });

  it('sends the old /admin addresses to Settings', () => {
    expect(legacyAdminRedirect('/admin/users')).toBe('/settings/users');
    expect(legacyAdminRedirect('/admin')).toBe('/settings');
    expect(legacyAdminRedirect('/admin/')).toBe('/settings/');
  });

  it('lists the API in Settings for everyone, the administration only for platform admins', () => {
    expect(SETTINGS_API_PATH).toBe('/settings/api');
    expect(settingsMenu(true).map((m) => [m.key, m.path])).toEqual([
      ['organizations', '/settings/organizations'],
      ['workspaces', '/settings/workspaces'],
      ['roles', '/settings/roles'],
      ['rules', '/settings/rules'],
      ['groups', '/settings/groups'],
      ['users', '/settings/users'],
      ['api', '/settings/api'],
    ]);
    expect(settingsMenu(false).map((m) => m.label)).toEqual(['API']);
  });
});
