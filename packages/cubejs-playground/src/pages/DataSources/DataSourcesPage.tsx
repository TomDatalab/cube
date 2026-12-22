import {
  Alert,
  Button,
  Card,
  Col,
  Form,
  Image,
  Input,
  Layout,
  message,
  Popconfirm,
  Row,
  Select,
  Space,
  Table,
  Tag,
  Tooltip,
  Typography,
  Empty,
} from 'antd';
import {
  ApiOutlined,
  ArrowLeftOutlined,
  CheckCircleFilled,
  DatabaseOutlined,
  DeleteOutlined,
  EditOutlined,
  HolderOutlined,
  PlusOutlined,
  WarningOutlined,
} from '@ant-design/icons';
import { useCallback, useEffect, useMemo, useState } from 'react';

import { usePlaygroundContext, useRbac } from '../../hooks';
import { authHeaders, ORGANIZATION_HEADER, onUnauthorized } from '../../shared/auth';
import { cubeCountByDataSource, fetchMetaGroups, MetaGroup, mergeMetaGroups } from '../../shared/meta-groups';
import { adminApi, Organization } from '../Admin/api';
import envVarsDbMap from '../../shared/env-vars-db-map';
import { byCategory } from '../../shared/connector-categories';
import { playgroundKeyHeaders, setPlaygroundKey } from '../../shared/helpers';
import Base64Upload from '../ConnectionWizard/components/Base64Upload';
import { connectionLabel, DATA_SOURCE_DRAG_TYPE, deleteConfirmation } from './organizationDrop';
import { OrganizationDropPanel } from './OrganizationDropPanel';
import {
  dataSourceSections, ownableOrganizations, scopeDataSources, scopeOrganizations,
} from './sections';
import { useScope } from '../../hooks/scope';
import { Content, Header } from '../components/Ui';
import { CONNECTOR_LOGOS } from '../../shared/connector-logos';
import { isSecretSetting } from '../../shared/secret-setting';

const { Title, Text, Paragraph } = Typography;

type Setting = {
  env: string;
  title?: string;
  type?: string;
  uploadTarget?: string;
  extractField?: { jsonField: string; formField: string };
};

type Database = {
  title: string;
  driver: string;
  logo?: string;
  instructions?: string;
  settings: Setting[];
};

type DataSource = {
  // With RBAC on, the id RBAC gave it.
  id?: string | null;
  name: string;
  type: string;
  host?: string | null;
  port?: number | null;
  database?: string | null;
  user?: string | null;
  hasPassword?: boolean;
  active: boolean;
  // With RBAC on, why its stored settings cannot be read.
  error?: string;
  // With RBAC on: the organization that owns it, `null` for none (Platform).
  organization?: { id: string; name: string } | null;
};

type TestState = { loading?: boolean; ok?: boolean; error?: string };

// Settings for a connector the wizard's map does not describe (SQLite,
// DuckDB, Trino, ...): the fields every server-based database takes.
const GENERIC_SETTINGS: Setting[] = [
  { env: 'CUBEJS_DB_HOST', title: 'Hostname' },
  { env: 'CUBEJS_DB_PORT', title: 'Port' },
  { env: 'CUBEJS_DB_NAME', title: 'Database' },
  { env: 'CUBEJS_DB_USER', title: 'Username' },
  { env: 'CUBEJS_DB_PASS', title: 'Password' },
];

const NAME_PATTERN = /^[a-z][a-z0-9_]{0,62}$/;

async function request(url: string, options: RequestInit = {}) {
  const response = await fetch(url, {
    ...options,
    headers: {
      'Content-Type': 'application/json',
      ...playgroundKeyHeaders(),
      ...(options.headers || {}),
    },
  });
  onUnauthorized(response);
  let body: any = null;
  try {
    body = await response.json();
  } catch {
    // An empty or non-JSON body; the status says enough.
  }
  if (!response.ok) {
    throw new Error(body?.error || `${response.status} ${response.statusText}`);
  }
  return body;
}

function databasesFor(connectors: string[]): Database[] {
  const known: Database[] = envVarsDbMap.flatMap((group) => group.databases.map(
    (db) => ({ ...db, settings: group.settings as Setting[] })
  ));
  const list = known.filter((db) => connectors.includes(db.driver));
  connectors
    .filter((driver) => !known.some((db) => db.driver === driver))
    .forEach((driver) => list.push({
      title: CONNECTOR_LOGOS[driver]?.title ?? driver,
      driver,
      logo: CONNECTOR_LOGOS[driver]?.logo,
      settings: GENERIC_SETTINGS,
    }));
  return list;
}

function DatabaseLogo({ db, size = 24 }: { db?: Database; size?: number }) {
  return db?.logo ? (
    <Image src={db.logo} preview={false} width={size} height={size} />
  ) : (
    <DatabaseOutlined style={{ fontSize: size * 0.8 }} />
  );
}

// Form.Item hands `value` and `onChange` to its direct child, so they must
// reach the input.
function SettingControl({ setting, ...props }: { setting: Setting; [prop: string]: any }) {
  if (isSecretSetting(setting.env)) {
    return <Input.Password autoComplete="new-password" {...props} />;
  }
  return <Input {...props} />;
}

export function DataSourcesPage() {
  const { basePath = '', rbac = false } = usePlaygroundContext() || {};
  // An organization owner gets here too: the server lists and accepts only
  // its own organizations' data sources. Moving one between organizations
  // stays with platform admins.
  const { isAdmin, session } = useRbac();
  const api = useMemo(() => adminApi(basePath), [basePath]);
  // With RBAC on every new data source belongs to an organization.
  const [organizations, setOrganizations] = useState<Organization[]>([]);
  const [dataSources, setDataSources] = useState<DataSource[]>([]);
  const [connectors, setConnectors] = useState<string[]>([]);
  const [editable, setEditable] = useState(false);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [tests, setTests] = useState<Record<string, TestState>>({});

  const [adding, setAdding] = useState(false);
  // The data source being edited; `adding` is set too, for the form.
  // `secrets` are the settings it has but the server does not send back.
  const [editing, setEditing] = useState<{ name: string; secrets: string[] } | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  const [initialValues, setInitialValues] = useState<Record<string, string>>({});
  const [selected, setSelected] = useState<Database | null>(null);
  const [formTest, setFormTest] = useState<TestState>({});
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [restarting, setRestarting] = useState<string | null>(null);
  const [form] = Form.useForm();
  // With RBAC on: the model's cubes by organization and data source, for
  // the cube counts and the problems of each organization.
  const [metaGroups, setMetaGroups] = useState<MetaGroup[] | null>(null);
  const [organizationFilter, setOrganizationFilter] = useState<string>('');

  const databases = useMemo(() => databasesFor(connectors), [connectors]);
  const databaseOf = (driver: string) => databases.find((db) => db.driver === driver);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      const body = await request('playground/data-sources');
      setDataSources(body.dataSources || []);
      setConnectors(body.connectors || []);
      setEditable(!!body.editable);
      setLoadError(null);
    } catch (e: any) {
      setLoadError(e.message);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    load();
  }, [load]);

  // Again after every load: a data source added, moved or deleted changes
  // which cubes compile.
  useEffect(() => {
    if (!rbac) {
      return undefined;
    }
    let live = true;
    const url = `${basePath.replace(/\/$/, '')}/v1/meta/groups`;
    const doFetch = (u: string, init: RequestInit) => fetch(u, init).then((r) => {
      onUnauthorized(r);
      return r;
    });
    // The answer is by scope: Platform with no header, then each organization.
    Promise.all([
      fetchMetaGroups(url, { headers: authHeaders() }, doFetch),
      ...organizations.map((o) => fetchMetaGroups(
        url,
        { headers: { ...authHeaders(), [ORGANIZATION_HEADER]: o.slug } },
        doFetch
      )),
    ]).then(([platform, ...perOrganization]) => {
      if (live) {
        setMetaGroups(platform ? mergeMetaGroups([platform, ...perOrganization.map((g) => g || [])]) : null);
      }
    });
    return () => {
      live = false;
    };
  }, [rbac, basePath, dataSources, organizations]);

  const cubeCounts = useMemo(() => cubeCountByDataSource(metaGroups || []), [metaGroups]);
  // Only what the top bar's scope shows: the connections of the chosen
  // workspace's organization (those released to it marked), or those of the
  // chosen organization.
  const scope = useScope(basePath);
  const [released, setReleased] = useState<{ workspace: string; names: string[] } | null>(null);
  const [scopeWorkspaceOrg, setScopeWorkspaceOrg] = useState<string | null>(null);
  useEffect(() => {
    if (!rbac || !scope.workspace) return undefined;
    let live = true;
    const ws = scope.workspace;
    setScopeWorkspaceOrg(null);
    Promise.all([
      api.releasedConnections(ws).catch(() => [] as string[]),
      api.workspace(ws).then((w) => w.organizationId ?? null).catch(() => null),
    ]).then(([names, org]) => {
      if (live) {
        setReleased({ workspace: ws, names });
        setScopeWorkspaceOrg(org);
      }
    });
    return () => {
      live = false;
    };
  }, [rbac, api, scope.workspace, dataSources]);
  const shownSources = useMemo(() => {
    if (!rbac) return dataSources;
    return scopeDataSources(dataSources, scope, scopeWorkspaceOrg);
  }, [rbac, dataSources, scope.workspace, scope.organizationId, scopeWorkspaceOrg]); // eslint-disable-line react-hooks/exhaustive-deps
  // The names released to the chosen workspace (its queries and data model
  // use only these), null without a workspace.
  const releasedHere = useMemo(
    () => (scope.workspace && released?.workspace === scope.workspace ? new Set(released.names) : null),
    [scope.workspace, released],
  );
  const shownOrganizations = useMemo(() => {
    if (!rbac) return organizations;
    return scopeOrganizations(organizations, scope, scopeWorkspaceOrg);
  }, [rbac, organizations, scope.workspace, scope.organizationId, scopeWorkspaceOrg]);
  const sections = useMemo(
    () => dataSourceSections(shownSources, shownOrganizations, metaGroups),
    [shownSources, shownOrganizations, metaGroups]
  );

  useEffect(() => {
    if (!rbac) {
      return;
    }
    api.organizations()
      .then(setOrganizations)
      .catch((e: any) => message.error(e.message));
  }, [rbac, api]);

  async function testExisting(name: string) {
    setTests((t) => ({ ...t, [name]: { loading: true } }));
    try {
      await request('playground/data-sources/test', {
        method: 'POST',
        body: JSON.stringify({ dataSource: name }),
      });
      setTests((t) => ({ ...t, [name]: { ok: true } }));
    } catch (e: any) {
      setTests((t) => ({ ...t, [name]: { ok: false, error: e.message } }));
    }
  }

  // When editing, every field the form shows is sent, empty ones too: the
  // server clears an emptied setting, and keeps a secret (the password, say)
  // if it is empty.
  function variables(values: Record<string, string>) {
    const out: Record<string, string> = editing ? {} : { CUBEJS_DB_TYPE: selected!.driver };
    selected!.settings
      .filter((s) => s.type !== 'base64upload')
      .forEach((s) => {
        if (values[s.env]) {
          out[s.env] = String(values[s.env]);
        } else if (editing) {
          out[s.env] = '';
        }
      });
    return out;
  }

  async function testForm() {
    const values = form.getFieldsValue();
    setFormTest({ loading: true });
    try {
      await request('playground/data-sources/test', {
        method: 'POST',
        body: JSON.stringify(
          editing
            ? { dataSource: editing.name, variables: variables(values) }
            : { variables: variables(values) }
        ),
      });
      setFormTest({ ok: true });
    } catch (e: any) {
      setFormTest({ ok: false, error: e.message });
    }
  }

  // The server replaces itself to load the new source; wait until it
  // answers again, then show the list it now serves. The new process has a
  // new key, so it is taken from the answer.
  async function waitForRestart(attempts = 60): Promise<void> {
    await new Promise((resolve) => setTimeout(resolve, attempts === 60 ? 2000 : 1000));
    try {
      const context = await request('playground/context');
      setPlaygroundKey(context.playgroundKey);
    } catch {
      if (attempts > 1) {
        await waitForRestart(attempts - 1);
      }
    }
  }

  async function save(values: Record<string, string>) {
    setSaving(true);
    setSaveError(null);
    try {
      const body = editing
        ? await request(`playground/data-sources/${encodeURIComponent(editing.name)}`, {
          method: 'PUT',
          body: JSON.stringify({ variables: variables(values) }),
        })
        : await request('playground/data-sources', {
          method: 'POST',
          body: JSON.stringify({
            name: values.name,
            variables: variables(values),
            ...(rbac ? { organizationId: values.organizationId } : {}),
          }),
        });
      const verb = editing ? 'updated' : 'saved';
      closeForm();
      await afterChange(body, verb);
    } catch (e: any) {
      setSaveError(e.message);
    } finally {
      setSaving(false);
    }
  }

  async function afterChange(body: { name: string; restarting: boolean }, verb: string) {
    setTests({});
    if (body.restarting) {
      setRestarting(`Data source ${body.name} ${verb}. Restarting the server to load it…`);
      await waitForRestart();
      setRestarting(null);
    }
    message.success(`Data source ${body.name} ${verb}`);
    await load();
  }

  async function startEdit(ds: DataSource) {
    try {
      const body = await request(`playground/data-sources/${encodeURIComponent(ds.name)}`);
      const db = databaseOf(body.type) || { title: body.type, driver: body.type, settings: GENERIC_SETTINGS };
      closeForm();
      setEditing({ name: ds.name, secrets: body.secrets || [] });
      setSelected(db);
      setInitialValues({ name: ds.name, ...body.variables });
      setAdding(true);
    } catch (e: any) {
      message.error(e.message);
    }
  }

  async function remove(name: string) {
    setDeleting(name);
    try {
      const body = await request(`playground/data-sources/${encodeURIComponent(name)}`, {
        method: 'DELETE',
      });
      await afterChange(body, 'deleted');
    } catch (e: any) {
      message.error(e.message, 8);
    } finally {
      setDeleting(null);
    }
  }

  function closeForm() {
    setEditing(null);
    setInitialValues({});
    setAdding(false);
    setSelected(null);
    setFormTest({});
    setSaveError(null);
    form.resetFields();
  }

  // With RBAC on, rows drag onto an organization of the side panel; never
  // `default`, which stays Platform.
  const draggable = (ds: DataSource) => rbac && isAdmin && ds.name !== 'default' && !restarting;

  function statusTag(ds: DataSource) {
    if (ds.error) {
      return (
        <Tooltip title={ds.error}>
          <Tag color="red">Unreadable</Tag>
        </Tooltip>
      );
    }
    if (!ds.active) {
      return <Tag color="orange">Restart pending</Tag>;
    }
    const test = tests[ds.name];
    if (test?.ok) {
      return <Tag color="green">Connected</Tag>;
    }
    if (test?.error) {
      return (
        <Tooltip title={test.error}>
          <Tag color="red">Failed</Tag>
        </Tooltip>
      );
    }
    return <Tag>Not tested</Tag>;
  }

  const columns = [
    ...(rbac ? [{
      key: 'drag',
      width: 32,
      render: (_: unknown, ds: DataSource) => (draggable(ds) ? (
        <HolderOutlined title="Drag onto an organization" style={{ color: 'var(--pg-muted, #a1a1b5)' }} />
      ) : null),
    }] : []),
    {
      title: 'Name',
      dataIndex: 'name',
      key: 'name',
      width: rbac ? 190 : undefined,
      render: (name: string, ds: DataSource) => (
        <div style={{ minWidth: 0 }}>
          <Text strong>{name}</Text>
          {rbac ? (
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
              {statusTag(ds)}
              {releasedHere?.has(name) ? (
                <Tooltip title="Released to the chosen workspace: its queries and data model use it">
                  <Tag color="green" data-testid={`released-${name}`}>Released</Tag>
                </Tooltip>
              ) : null}
              {ds.id ? (
                <Text
                  type="secondary"
                  copyable={{ text: ds.id, tooltips: ['Copy id', 'Copied'] }}
                  style={{ fontFamily: 'monospace', fontSize: 11 }}
                  title={ds.id}
                >
                  {ds.id.slice(0, 8)}
                </Text>
              ) : null}
            </div>
          ) : null}
        </div>
      ),
    },
    {
      title: 'Type',
      dataIndex: 'type',
      key: 'type',
      width: rbac ? 68 : undefined,
      render: (type: string) => (rbac ? (
        <Tooltip title={databaseOf(type)?.title || type}>
          <span><DatabaseLogo db={databaseOf(type)} size={20} /></span>
        </Tooltip>
      ) : (
        <Space>
          <DatabaseLogo db={databaseOf(type)} size={20} />
          {databaseOf(type)?.title || type}
        </Space>
      )),
    },
    // The sections below say the owner; the column says how many of the
    // model's cubes and views read the data source.
    ...(rbac ? [{
      title: 'Cubes',
      key: 'cubes',
      width: 64,
      align: 'right' as const,
      render: (_: unknown, ds: DataSource) => (metaGroups ? (
        <span title={`Cubes and views on ${ds.name}`}>{cubeCounts[ds.name] || 0}</span>
      ) : '—'),
    }] : []),
    ...(rbac ? [{
      title: 'Connection',
      key: 'connection',
      ellipsis: true,
      render: (_: unknown, ds: DataSource) => {
        const label = connectionLabel(ds);
        return <span title={label}>{label}</span>;
      },
    }] : [
      {
        title: 'Host',
        key: 'host',
        render: (_: unknown, ds: DataSource) => (ds.host ? `${ds.host}${ds.port ? `:${ds.port}` : ''}` : '—'),
      },
      {
        title: 'Database',
        dataIndex: 'database',
        key: 'database',
        render: (v?: string | null) => v || '—',
      },
      {
        title: 'User',
        dataIndex: 'user',
        key: 'user',
        render: (v?: string | null) => v || '—',
      },
    ]),
    ...(rbac ? [] : [{
      title: 'Status',
      key: 'status',
      render: (_: unknown, ds: DataSource) => statusTag(ds),
    }]),
    {
      title: '',
      key: 'actions',
      align: 'right' as const,
      // With RBAC the table shares the row with the organizations: the
      // actions are icons, in a column of their own width.
      ...(rbac ? { width: 100 } : {}),
      render: (_: unknown, ds: DataSource) => (
        <Space size={rbac ? 4 : 8}>
          <Tooltip title={rbac ? 'Test connection' : undefined}>
            <Button
              size="small"
              icon={rbac ? <ApiOutlined /> : undefined}
              aria-label="Test connection"
              disabled={!ds.active}
              loading={tests[ds.name]?.loading}
              onClick={() => testExisting(ds.name)}
            >
              {rbac ? null : 'Test connection'}
            </Button>
          </Tooltip>
          {editable ? (
            <>
              <Tooltip title={rbac ? 'Edit' : undefined}>
                <Button
                  size="small"
                  icon={<EditOutlined />}
                  aria-label="Edit"
                  data-testid={`data-source-edit-${ds.name}`}
                  disabled={!!restarting || !!ds.error}
                  onClick={() => startEdit(ds)}
                >
                  {rbac ? null : 'Edit'}
                </Button>
              </Tooltip>
              {ds.name === 'default' ? (
                <Tooltip title="The default data source cannot be deleted">
                  <Button size="small" danger icon={<DeleteOutlined />} aria-label="Delete" disabled>
                    {rbac ? null : 'Delete'}
                  </Button>
                </Tooltip>
              ) : (
                <Popconfirm
                  title={deleteConfirmation(ds.name, rbac)}
                  okText="Delete"
                  okButtonProps={{ danger: true }}
                  onConfirm={() => remove(ds.name)}
                >
                  <Button
                    size="small"
                    danger
                    icon={<DeleteOutlined />}
                    aria-label="Delete"
                    title={rbac ? 'Delete' : undefined}
                    data-testid={`data-source-delete-${ds.name}`}
                    loading={deleting === ds.name}
                    disabled={!!restarting}
                  >
                    {rbac ? null : 'Delete'}
                  </Button>
                </Popconfirm>
              )}
            </>
          ) : null}
        </Space>
      ),
    },
  ];

  function renderPicker() {
    return (
      <>
        <Paragraph>Choose the database to connect to.</Paragraph>
        {byCategory(databases).map(({ category, items }) => (
          <section key={category.key} data-testid={`data-source-category-${category.key}`} style={{ marginBottom: 24 }}>
            <Title level={5} style={{ marginBottom: 12 }}>{category.title}</Title>
            <Row gutter={[16, 16]}>
              {items.map((db) => (
                <Col key={db.driver} xs={24} sm={12} md={8} lg={6}>
                  <Card
                    hoverable
                    size="small"
                    data-testid={`data-source-db-${db.driver}`}
                    onClick={() => {
                      setSelected(db);
                      setFormTest({});
                    }}
                  >
                    <Space>
                      <DatabaseLogo db={db} size={28} />
                      <Text strong>{db.title}</Text>
                    </Space>
                  </Card>
                </Col>
              ))}
            </Row>
          </section>
        ))}
      </>
    );
  }

  function renderForm(db: Database) {
    return (
      <Row gutter={48}>
        <Col xs={24} lg={12}>
          <Space style={{ marginBottom: 16 }}>
            {!editing ? (
              <Button icon={<ArrowLeftOutlined />} onClick={() => setSelected(null)}>
                Change database
              </Button>
            ) : null}
            <DatabaseLogo db={db} size={28} />
            <Text strong>{db.title}</Text>
          </Space>

          {db.instructions ? (
            // The wizard's own copy, with its links.
            // eslint-disable-next-line react/no-danger
            <Paragraph><span dangerouslySetInnerHTML={{ __html: db.instructions }} /></Paragraph>
          ) : null}

          <Form
            key={editing?.name || 'new'}
            form={form}
            initialValues={initialValues}
            layout="vertical"
            onFinish={save}
            onValuesChange={() => setFormTest({})}
          >
            <Form.Item
              label="Name"
              name="name"
              extra={editing
                ? 'The name cannot change: the data model refers to it.'
                : 'Used as data_source: in the data model. Lower-case letters, digits and _.'}
              rules={editing ? [] : [
                { required: true, message: 'Give the data source a name' },
                { pattern: NAME_PATTERN, message: 'Start with a letter; use only a-z, 0-9 and _' },
                {
                  validator: (_, value) => (dataSources.some((ds) => ds.name === value)
                    ? Promise.reject(new Error('A data source with this name exists'))
                    : Promise.resolve()),
                },
              ]}
            >
              <Input placeholder="sales" disabled={!!editing} />
            </Form.Item>

            {rbac && !editing ? (
              <Form.Item
                label="Organization"
                name="organizationId"
                extra={isAdmin
                  ? 'The organization that owns the data source. Its owners release it to their workspaces; only platform admins edit or delete it.'
                  : 'The organization that owns the data source. Its owners edit it, delete it and release it to their workspaces.'}
                rules={[{ required: true, message: 'Choose the organization that owns the data source' }]}
              >
                <Select
                  showSearch
                  optionFilterProp="label"
                  placeholder="Organization"
                  aria-label="Organization"
                  options={ownableOrganizations(organizations, {
                    isAdmin,
                    owned: session?.user.ownedOrganizations ?? [],
                  }).map((o) => ({ value: o.id, label: o.name }))}
                />
              </Form.Item>
            ) : null}

            {db.settings.map((setting) => (setting.type === 'base64upload' ? (
              <Form.Item key={setting.env} label={setting.title}>
                <Base64Upload
                  onInput={({ raw, encoded }) => {
                    if (setting.uploadTarget) {
                      form.setFieldsValue({ [setting.uploadTarget]: encoded });
                    }
                    if (setting.extractField) {
                      form.setFieldsValue({
                        [setting.extractField.formField]: raw[setting.extractField.jsonField],
                      });
                    }
                  }}
                />
              </Form.Item>
            ) : (
              <Form.Item key={setting.env} label={setting.title || setting.env} name={setting.env}>
                <SettingControl
                  setting={setting}
                  placeholder={editing?.secrets.includes(setting.env)
                    ? 'Leave empty to keep the current value'
                    : undefined}
                />
              </Form.Item>
            )))}

            {formTest.ok ? (
              <Paragraph>
                <Text type="success">
                  <CheckCircleFilled /> Connected
                </Text>
              </Paragraph>
            ) : null}
            {formTest.error ? (
              <Alert type="error" showIcon message={formTest.error} style={{ marginBottom: 16 }} />
            ) : null}
            {saveError ? (
              <Alert type="error" showIcon message={saveError} style={{ marginBottom: 16 }} />
            ) : null}

            <Space>
              <Button onClick={testForm} loading={formTest.loading}>
                Test connection
              </Button>
              <Button type="primary" htmlType="submit" loading={saving} data-testid="data-source-save">
                Save
              </Button>
            </Space>
          </Form>
        </Col>
        <Col xs={24} lg={12}>
          <Alert
            type="info"
            showIcon
            message="What saving does"
            description={editing ? (
              <>
                The connection is tested with the new settings first and saved only if it
                works. {rbac ? (
                  <>Its settings are saved in RBAC, the password encrypted.</>
                ) : (
                  <>
                    Each setting is changed where it is read from: the variable{' '}
                    <Text code>cube.yml</Text> names for it, or <Text code>.env</Text>.
                  </>
                )} The server restarts to load it, which takes a few seconds.
              </>
            ) : (
              <>
                The connection is tested first and saved only if it works. {rbac ? (
                  <>Its settings are saved in RBAC, the password encrypted,</>
                ) : (
                  <>
                    The data source is added to <Text code>cube.yml</Text>, its settings (password
                    included) go to <Text code>.env</Text>,
                  </>
                )} and the server restarts to load it, which takes a few seconds. Then point cubes at it with <Text code>data_source: &lt;name&gt;</Text>,
                or generate them from the Data Model page.
              </>
            )}
          />
        </Col>
      </Row>
    );
  }

  return (
    <Layout>
      <Header>
        <Row justify="space-between" align="middle">
          <Title>Data Source</Title>
          {!adding && editable ? (
            <Button
              type="primary"
              icon={<PlusOutlined />}
              data-testid="data-source-add"
              onClick={() => setAdding(true)}
              disabled={!!restarting}
            >
              Add data source
            </Button>
          ) : null}
        </Row>
      </Header>

      <Content>
        {restarting ? (
          <Alert
            type="info"
            showIcon
            style={{ marginBottom: 24 }}
            message={restarting}
          />
        ) : null}
        {loadError ? (
          <Alert type="error" showIcon style={{ marginBottom: 24 }} message="Cannot read the data sources" description={loadError} />
        ) : null}
        {!loading && !editable && !loadError ? (
          <Alert
            type="warning"
            showIcon
            style={{ marginBottom: 24 }}
            message="This deployment has no cube.yml, so data sources cannot be added here."
          />
        ) : null}

        {adding ? (
          <Card
            title={editing ? `Edit data source ${editing.name}` : 'New data source'}
            extra={<Button type="text" onClick={closeForm}>Cancel</Button>}
            style={{ marginBottom: 24 }}
          >
            {selected ? renderForm(selected) : renderPicker()}
          </Card>
        ) : null}

        <Row gutter={[24, 24]}>
          <Col xs={24} xl={rbac && isAdmin ? 15 : 24}>
            {rbac ? (
              <Space direction="vertical" size={16} style={{ width: '100%' }}>
                <Select
                  size="small"
                  aria-label="Organization"
                  data-testid="data-source-organization-filter"
                  style={{ width: 240 }}
                  value={sections.some((sec) => sec.key === organizationFilter) ? organizationFilter : ''}
                  onChange={setOrganizationFilter}
                  options={[
                    { value: '', label: 'All organizations' },
                    ...sections.map((sec) => ({
                      value: sec.key,
                      label: `${sec.name} (${sec.dataSources.length})`,
                    })),
                  ]}
                />
                {sections
                  .filter((sec) => !organizationFilter || sec.key === organizationFilter
                    || !sections.some((other) => other.key === organizationFilter))
                  .map((sec) => (
                    <section key={sec.key} data-testid="data-source-section" data-organization={sec.key}>
                      <Space align="baseline" size={8} style={{ marginBottom: 8 }} wrap>
                        <Title level={5} style={{ margin: 0 }}>{sec.name}</Title>
                        <Text type="secondary">
                          {sec.dataSources.length} data source{sec.dataSources.length === 1 ? '' : 's'}
                          {metaGroups ? ` · ${sec.cubes} cube${sec.cubes === 1 ? '' : 's'}` : ''}
                        </Text>
                        {sec.errors ? (
                          <Tooltip title="Cubes of this organization were rejected: see Data Model for why">
                            <Tag color="red" icon={<WarningOutlined />}>
                              {sec.errors} problem{sec.errors === 1 ? '' : 's'}
                            </Tag>
                          </Tooltip>
                        ) : null}
                      </Space>
                      {sec.dataSources.length ? (
                        <Table<DataSource>
                          rowKey="name"
                          size="small"
                          loading={loading}
                          dataSource={sec.dataSources}
                          columns={columns}
                          pagination={false}
                          // Fixed widths, the Connection column takes the rest
                          // and ends in an ellipsis: no sideways scrolling.
                          tableLayout="fixed"
                          onRow={(ds) => (draggable(ds) ? {
                            draggable: true,
                            onDragStart: (e) => {
                              e.dataTransfer.setData(DATA_SOURCE_DRAG_TYPE, ds.name);
                              e.dataTransfer.effectAllowed = 'move';
                            },
                            style: { cursor: 'grab' },
                          } : {})}
                        />
                      ) : (
                        <Empty
                          image={Empty.PRESENTED_IMAGE_SIMPLE}
                          description={sec.key === 'platform'
                            ? 'No Platform data sources'
                            : 'No data sources: drag one onto this organization in the Organizations panel'}
                        />
                      )}
                    </section>
                  ))}
              </Space>
            ) : (
              <Table<DataSource>
                rowKey="name"
                loading={loading}
                dataSource={dataSources}
                columns={columns}
                pagination={false}
              />
            )}
          </Col>
          {rbac && isAdmin ? (
            // Beside the table, as Admin → Users; below it on narrow screens.
            <Col xs={24} xl={9}>
              <Title level={5}>Organizations</Title>
              <OrganizationDropPanel
                api={api}
                organizations={organizations}
                dataSources={dataSources}
                onChanged={load}
                disabled={!!restarting}
              />
            </Col>
          ) : null}
        </Row>
      </Content>
    </Layout>
  );
}
