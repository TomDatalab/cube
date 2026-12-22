import ReactDOM from 'react-dom';
import { Redirect, Router, Route } from 'react-router-dom';
import { createHashHistory } from 'history';

import App from './App';
import { page } from './events';
import {
  ExplorePage,
  ConnectionWizardPage,
  SchemaPage,
  IndexPage,
  DataSourcesPage,
  DashboardPage,
  DashboardsPage,
  FormsPage,
  StoragePage,
  StorageMonitorRoute,
  PipelinesRoutes,
} from './pages';
import { SecurityContextProvider } from './components/SecurityContext/SecurityContextProvider';
import { AppContextProvider } from './components/AppContext';
import { AdminOnly } from './components/AdminOnly/AdminOnly';
import { OwnerOrAdmin } from './components/AdminOnly/OwnerOrAdmin';
import { PLAYGROUND_PATH } from './shared/paths';
import { SQL_RUNNER_PATH } from './pages/Explorer/sqlRunner';
import { SqlRunnerPage } from './pages/Explorer/SqlRunnerPage';
import { legacyAdminRedirect, SETTINGS_API_PATH, SETTINGS_PATH } from './pages/Admin/sections';
import { SettingsPage } from './pages/Settings/SettingsPage';

const history = createHashHistory();
history.listen((location) => {
  const { search, ...props } = location;
  page(props);
});

async function onTokenPayloadChange(payload: Record<string, any>, token) {
  if (token != null) {
    return token;
  }

  const response = await fetch('playground/token', {
    method: 'post',
    headers: {
      'Content-Type': 'application/json',
    },
    body: JSON.stringify({
      payload,
    }),
  });
  const json = await response.json();
  return json.token;
}

if (
  window.location.port === '3080'
  && window.location.pathname.includes('/playground/live-preview/start')
) {
  fetch(window.location.pathname).then(() => window.close());
}

ReactDOM.render(
  <Router history={history}>
    <AppContextProvider
      playgroundContext={{
        isCloud: false,
      }}
    >
      <App>
        <Route key="index" exact path="/" component={IndexPage} />
        {/* The Playground lives in the Data Explorer; /build is its old address, in saved links. */}
        <Route
          key="build"
          path="/build"
          render={({ location }) => (
            <Redirect to={{ pathname: PLAYGROUND_PATH, search: location.search, hash: location.hash }} />
          )}
        />
        <Route
          key="playground"
          exact
          path={PLAYGROUND_PATH}
          component={(props) => (
            <SecurityContextProvider
              onTokenPayloadChange={onTokenPayloadChange}
            >
              <ExplorePage {...props} />
            </SecurityContextProvider>
          )}
        />
        <Route key="sql-runner" path={`${SQL_RUNNER_PATH}/:connection?`} component={SqlRunnerPage} />
        <Route key="explorer-dashboards" path="/explorer/dashboards/:id?" component={DashboardsPage} />
        <Route key="explorer-forms" path="/explorer/forms/:id?" component={FormsPage} />
        <Route key="storage-files" path="/storage/files/:folderId?" component={StoragePage} />
        <Route key="storage" exact path="/storage" component={StorageMonitorRoute} />
        <Route key="explorer" exact path="/explorer" render={() => <Redirect to="/explorer/dashboards" />} />
        <Route key="dashboard" path="/dashboard" render={() => <AdminOnly><DashboardPage /></AdminOnly>} />
        <Route
          key="schema"
          path="/schema"
          render={(props) => <OwnerOrAdmin><SchemaPage {...props} /></OwnerOrAdmin>}
        />
        {/* Data Engineering › Data Pipelines: every member; the server checks each action. */}
        <Route key="pipelines" path="/pipelines" component={PipelinesRoutes} />
        <Route
          key="data-sources"
          path="/data-sources"
          render={() => <OwnerOrAdmin><DataSourcesPage /></OwnerOrAdmin>}
        />
        <Route
          key="connection"
          path="/connection"
          render={() => <AdminOnly><ConnectionWizardPage history={history} /></AdminOnly>}
        />
        <Route
          key="settings"
          path={SETTINGS_PATH}
          component={SettingsPage}
        />
        {/* Administration's old address, in saved links. */}
        <Route
          key="admin"
          path="/admin"
          render={({ location }) => (
            <Redirect to={{ pathname: legacyAdminRedirect(location.pathname), search: location.search }} />
          )}
        />
        {/* The API reference moved into Settings. */}
        <Route
          key="api"
          path="/api"
          render={() => <Redirect to={SETTINGS_API_PATH} />}
        />
        {/* The page's old address, in saved links. */}
        <Route
          key="frontend-integrations"
          path="/frontend-integrations"
          render={() => <Redirect to={SETTINGS_API_PATH} />}
        />
      </App>
    </AppContextProvider>
  </Router>,
  // eslint-disable-next-line no-undef
  document.getElementById('playground-root')
);
