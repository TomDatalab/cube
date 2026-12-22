import { Redirect, useLocation } from 'react-router-dom';

import { AdminPage } from '../Admin/AdminPage';
import { SETTINGS_API_PATH } from '../Admin/sections';
import { ApiPage } from '../Api/ApiPage';
import { SettingsLayout, useAdministers } from './SettingsLayout';

// /settings: the API reference for everyone, the administration
// (/settings/<section>) for platform admins; anyone else, and everyone
// without RBAC, lands on the API.
export function SettingsPage() {
  const { pathname } = useLocation();
  const administers = useAdministers();

  if (pathname === SETTINGS_API_PATH || pathname.startsWith(`${SETTINGS_API_PATH}/`)) {
    return (
      <SettingsLayout active="api" title="API">
        <ApiPage embedded />
      </SettingsLayout>
    );
  }
  if (!administers) {
    return <Redirect to={SETTINGS_API_PATH} />;
  }
  return <AdminPage />;
}
