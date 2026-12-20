import { CodeOutlined } from '@ant-design/icons';
import { ReactNode } from 'react';
import { Link } from 'react-router-dom';

import { cn } from '@/lib/utils';

import { ADMIN_ICONS } from '../../components/Sidebar/Sidebar';
import { useRbac } from '../../hooks';
import { SettingsEntry, settingsMenu } from '../Admin/sections';
import { Content, Header } from '../components/Ui';

const ICONS: Record<SettingsEntry['key'], ReactNode> = { ...ADMIN_ICONS, api: <CodeOutlined /> };

// Whether this user gets the administration in Settings: platform admins,
// with RBAC on (without it there is nothing to administer).
export function useAdministers(): boolean {
  const { enabled, isAdmin } = useRbac();
  return Boolean(enabled && isAdmin);
}

type Props = {
  active: SettingsEntry['key'];
  title: string;
  children: ReactNode;
};

// The Settings page's frame: its title, its own menu on the left (a row of
// tabs on narrow screens) and the section on the right.
export function SettingsLayout({ active, title, children }: Props) {
  const menu = settingsMenu(useAdministers());

  return (
    <div className="tw:text-foreground">
      <Header>
        <h1 className="tw:text-3xl tw:font-semibold">Settings</h1>
      </Header>
      <Content className="tw:pb-8">
        <div className="tw:flex tw:flex-col tw:gap-6 tw:md:flex-row">
          <nav aria-label="Settings" className="tw:flex tw:shrink-0 tw:gap-1 tw:overflow-x-auto tw:md:w-48 tw:md:flex-col" data-testid="settings-menu">
            {menu.map((entry) => {
              const current = entry.key === active;
              return (
                <Link
                  key={entry.key}
                  to={entry.path}
                  aria-current={current ? 'page' : undefined}
                  className={cn(
                    'tw:flex tw:items-center tw:gap-2 tw:rounded-md tw:px-3 tw:py-2 tw:text-sm tw:whitespace-nowrap tw:transition-colors',
                    current
                      ? 'tw:bg-accent tw:font-medium tw:text-accent-foreground'
                      : 'tw:text-muted-foreground tw:hover:bg-muted tw:hover:text-foreground',
                  )}
                >
                  {ICONS[entry.key]}
                  {entry.label}
                </Link>
              );
            })}
          </nav>
          <div className="tw:min-w-0 tw:flex-1">
            <h2 className="tw:mb-4 tw:text-xl tw:font-semibold">{title}</h2>
            {children}
          </div>
        </div>
      </Content>
    </div>
  );
}
