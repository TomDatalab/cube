// The pipelines' pages, each loaded on first visit (the editor brings React
// Flow along): the list, the monitor, a run and the editor.

import { lazy, Suspense } from 'react';
import { Route, Switch } from 'react-router-dom';

import { Spinner } from '@/components/kit';

const PipelinesListPage = lazy(() => import('./PipelinesListPage'));
const MonitorPage = lazy(() => import('./MonitorPage'));
const RunDetailPage = lazy(() => import('./RunDetailPage'));
const PipelineEditorPage = lazy(() => import('./PipelineEditorPage'));

export function PipelinesRoutes() {
  return (
    <Suspense fallback={<div className="tw:flex tw:h-full tw:items-center tw:justify-center"><Spinner className="tw:size-6" /></div>}>
      <Switch>
        <Route exact path="/pipelines/monitor" component={MonitorPage} />
        <Route exact path="/pipelines/runs/:runId" component={RunDetailPage} />
        <Route exact path="/pipelines/:id" component={PipelineEditorPage} />
        <Route path="/pipelines" component={PipelinesListPage} />
      </Switch>
    </Suspense>
  );
}

export default PipelinesRoutes;
