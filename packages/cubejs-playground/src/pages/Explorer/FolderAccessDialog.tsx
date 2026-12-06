import { FormEvent, useEffect, useMemo, useState } from 'react';
import { CircleAlert, Trash2 } from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import {
  Confirm, EmptyState, Field, FormDialog, notify, SimpleSelect, Spinner, Tag,
} from '@/components/kit';

import { adminApi, OrgRole, Rule } from '../Admin/api';
import type { Folder, WorkspaceSummary } from './dashboards';

// `MAX_DESCRIPTION` and `MAX_TYPE` in `cubeserver/src/rbac/handlers/rules.rs`.
const MAX_DESCRIPTION = 500;
const MAX_TYPE = 100;

type Props = {
  basePath: string;
  // Open while set.
  target: { folder: Folder; workspace: WorkspaceSummary } | null;
  onClose: () => void;
  // The role permissions that apply to this kind of folder (storage folders: the files ones).
  permissions?: string[];
  // What an open folder gives, in the dialog's description.
  openText?: string;
  // Those permissions as the hint under the form names them.
  permissionsLabel?: string;
};

const OBJECT_PERMISSIONS = ['read_objects', 'write_objects', 'manage'];

// A folder's rules, and a new one: a description, a type and one of the
// organization's roles, valid in the folder (and the open folders below it).
// Members join the rule in Admin → Rules or Users.
export function FolderAccessDialog({
  basePath, target, onClose, permissions = OBJECT_PERMISSIONS, openText, permissionsLabel = 'Read objects, Write objects and Manage',
}: Props) {
  const api = useMemo(() => adminApi(basePath), [basePath]);
  const [rules, setRules] = useState<Rule[] | null>(null);
  const [roles, setRoles] = useState<OrgRole[]>([]);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [description, setDescription] = useState('');
  const [type, setType] = useState('');
  const [role, setRole] = useState<string | undefined>();
  const [missing, setMissing] = useState<{ description?: string; type?: string; role?: string }>({});
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const folderId = target?.folder.id;
  const workspaceId = target?.workspace.id;
  const organizationId = target?.workspace.organizationId;

  async function loadRules(ws: string, folder: string) {
    const all = await api.rulesOf(ws);
    return all.filter((r) => r.folderId === folder);
  }

  useEffect(() => {
    if (!folderId || !workspaceId || !organizationId) return undefined;
    let live = true;
    setRules(null);
    setRoles([]);
    setLoadError(null);
    setDescription('');
    setType('');
    setRole(undefined);
    setMissing({});
    setError(null);
    Promise.all([loadRules(workspaceId, folderId), api.roles(organizationId)]).then(
      ([r, o]) => {
        if (!live) return;
        setRules(r);
        setRoles(o);
        setRole((current) => current ?? o.find((x) => x.builtin === 'viewer')?.id);
      },
      (e) => live && setLoadError(e?.message || 'Could not load the folder\'s rules')
    );
    return () => {
      live = false;
    };
  }, [api, folderId, workspaceId, organizationId]);

  async function create(event?: FormEvent) {
    event?.preventDefault();
    if (!target) return;
    const lacking = {
      description: !description.trim() ? 'Describe the rule' : (description.length > MAX_DESCRIPTION ? `At most ${MAX_DESCRIPTION} characters` : undefined),
      type: !type.trim() ? 'Type a type' : (type.length > MAX_TYPE ? `At most ${MAX_TYPE} characters` : undefined),
      role: role ? undefined : 'Pick a role',
    };
    setMissing(lacking);
    if (lacking.description || lacking.type || lacking.role) return;
    setSaving(true);
    setError(null);
    try {
      await api.createRule(target.workspace.id, {
        description: description.trim(), type: type.trim(), roleId: role!, folderId: target.folder.id,
      });
      notify.success(`${description.trim()} saved`);
      setDescription('');
      setType('');
      setRules(await loadRules(target.workspace.id, target.folder.id));
    } catch (e: any) {
      setError(e?.message || 'Could not create the rule');
    } finally {
      setSaving(false);
    }
  }

  async function remove(rule: Rule) {
    if (!target) return;
    try {
      await api.deleteRule(rule.id);
      notify.success(`${rule.description} deleted`);
      setRules(await loadRules(target.workspace.id, target.folder.id));
    } catch (e: any) {
      notify.error(e?.message || 'Could not delete the rule');
    }
  }

  const roleOptions = roles
    // Only these permissions apply to a folder.
    .map((r) => ({
      value: r.id,
      label: `${r.name} — ${r.permissions.filter((p) => permissions.includes(p)).join(', ') || 'no folder access'}`,
    }));

  return (
    <FormDialog
      open={target != null}
      title={target ? `Access to ${target.folder.name}` : ''}
      description={target?.folder.restricted
        ? 'Restricted: only the members of these rules (and the workspace\'s managers) see this folder.'
        : (openText ?? 'Open: everyone who reads the workspace\'s dashboards reads this folder; these rules add access.')}
      onClose={onClose}
      onOk={() => create()}
      okText="Add rule"
      saving={saving}
      okDisabled={!rules}
    >
      <div className="tw:flex tw:flex-col tw:gap-4" data-testid="folder-access">
        {loadError ? (
          <Alert variant="destructive">
            <CircleAlert />
            <AlertDescription>{loadError}</AlertDescription>
          </Alert>
        ) : null}
        {!rules && !loadError ? <Spinner className="tw:mx-auto" /> : null}
        {rules && rules.length === 0 ? <EmptyState className="tw:py-2">No rules on this folder yet.</EmptyState> : null}
        {rules && rules.length > 0 ? (
          <ul className="tw:m-0 tw:list-none tw:divide-y tw:rounded-md tw:border tw:p-0">
            {rules.map((r) => (
              <li key={r.id} className="tw:flex tw:items-center tw:gap-2 tw:px-3 tw:py-2 tw:text-sm">
                <span className="tw:min-w-0 tw:flex-1 tw:truncate" title={r.description}>{r.description}</span>
                <span className="tw:text-muted-foreground">{r.type}</span>
                <Tag>{r.roleName}</Tag>
                <Confirm title={`Delete ${r.description}? Its members lose the access it gives.`} onConfirm={() => remove(r)}>
                  <Button size="icon-sm" variant="outline" className="tw:text-destructive" aria-label={`Delete ${r.description}`}>
                    <Trash2 />
                  </Button>
                </Confirm>
              </li>
            ))}
          </ul>
        ) : null}

        <form className="tw:flex tw:flex-col tw:gap-3" onSubmit={create} noValidate>
          <h5 className="tw:m-0 tw:text-sm tw:font-semibold">New rule on this folder</h5>
          <Field label="Description" htmlFor="folder-rule-description" error={missing.description}>
            <Input
              id="folder-rule-description"
              autoComplete="off"
              maxLength={MAX_DESCRIPTION}
              value={description}
              aria-invalid={Boolean(missing.description)}
              onChange={(e) => {
                setDescription(e.target.value);
                setMissing((m) => ({ ...m, description: undefined }));
              }}
            />
          </Field>
          <Field label="Type" htmlFor="folder-rule-type" error={missing.type}>
            <Input
              id="folder-rule-type"
              autoComplete="off"
              maxLength={MAX_TYPE}
              value={type}
              aria-invalid={Boolean(missing.type)}
              onChange={(e) => {
                setType(e.target.value);
                setMissing((m) => ({ ...m, type: undefined }));
              }}
            />
          </Field>
          <Field label="Role" htmlFor="folder-rule-role" error={missing.role}>
            <SimpleSelect
              id="folder-rule-role"
              value={role}
              options={roleOptions}
              loading={!rules && !loadError}
              onChange={(v) => {
                setRole(v);
                setMissing((m) => ({ ...m, role: undefined }));
              }}
            />
          </Field>
          <p className="tw:m-0 tw:text-sm tw:text-muted-foreground">
            {permissionsLabel}
            {' '}
            of the role apply to the folder; add members to the rule in
            Admin → Rules or Users.
          </p>
          {error ? (
            <Alert variant="destructive">
              <CircleAlert />
              <AlertDescription>{error}</AlertDescription>
            </Alert>
          ) : null}
          <button type="submit" hidden aria-hidden tabIndex={-1} />
        </form>
      </div>
    </FormDialog>
  );
}
