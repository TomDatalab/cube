import { EmptyState } from '@/components/kit';

import { Content, Header } from '../components/Ui';

// A placeholder for now: the page exists, its panels come later.
export function DashboardPage() {
  return (
    <div className="tw:text-foreground">
      <Header>
        <h1 className="tw:text-3xl tw:font-semibold">Dashboard</h1>
      </Header>
      <Content className="tw:pb-12">
        <div data-testid="dashboard-empty">
          <EmptyState>Nenhum painel ainda</EmptyState>
        </div>
      </Content>
    </div>
  );
}
