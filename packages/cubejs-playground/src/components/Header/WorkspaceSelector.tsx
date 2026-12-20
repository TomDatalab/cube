import { Tooltip, Typography } from 'antd';
import {
  Building2, Check, ChevronDown, Layers, Loader2,
} from 'lucide-react';
import { useEffect, useRef, useState } from 'react';

import { cn } from '@/lib/utils';
import {
  Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList,
} from '@/components/ui/command';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';

import { useIsMounted, useWorkspace } from '../../hooks';
import { useOrganizationScope } from '../../hooks/workspace';
import { adminApi } from '../../pages/Admin/api';
import { chooseOrganizationScope, chooseWorkspace, PLATFORM_SCOPE } from '../../shared/auth';
import { sessionFetchJson } from '../../shared/helpers';
import { adminScope, dropdownGroups, nextChoice } from './workspaceChoice';

const PAGE_SIZE = 50;
const DEBOUNCE_MS = 300;

type Option = { value: string; label: string; organization: string; name: string };
type Org = { slug: string; name: string };

type Props = {
  basePath: string;
  isAdmin: boolean;
};

const label = (orgName: string, wsName: string) => `${orgName} / ${wsName}`;
const option = (orgName: string, wsName: string, id: string): Option => ({
  value: id, label: label(orgName, wsName), organization: orgName, name: wsName,
});

// The first workspaces matching `q` that the caller can see.
async function searchWorkspaces(base: string, q: string): Promise<Option[]> {
  const params = new URLSearchParams({ limit: String(PAGE_SIZE) });
  if (q.trim()) {
    params.set('q', q.trim());
  }
  const { workspaces = [] } = await sessionFetchJson(`${base}/v1/workspaces?${params}`);
  return workspaces.map((ws) => option(ws.organizationName, ws.name, String(ws.id)));
}

// A workspace outside the first page, or null when the server says it is
// gone or not visible (404).
async function workspaceOption(base: string, id: string): Promise<Option | null> {
  try {
    const ws = await sessionFetchJson(`${base}/v1/workspaces/${encodeURIComponent(id)}`);
    const org = await sessionFetchJson(
      `${base}/v1/organizations/${encodeURIComponent(ws.organizationId)}`
    );
    return option(org.name, ws.name, id);
  } catch (e) {
    if (/not found|404/i.test(String((e as Error).message))) {
      return null;
    }
    throw e;
  }
}

// Picks the workspace every data request is scoped to (an admin may pick an
// organization's "All workspaces"): a button that opens an animated,
// searchable list, by organization. Changing it reloads the page, so the
// query builder, meta and GraphQL start over in the new one (or, with storage
// blocked, applies it live: see `chooseWorkspace`).
export function WorkspaceSelector({ basePath, isAdmin }: Props) {
  const isMounted = useIsMounted();
  const base = basePath.replace(/\/$/, '');
  const [options, setOptions] = useState<Option[] | null>(null);
  const [orgs, setOrgs] = useState<Org[]>([]);
  const [loading, setLoading] = useState(false);
  const [currentOption, setCurrentOption] = useState<Option | null>(null);
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [error, setError] = useState<string | null>(null);
  const current = useWorkspace();
  const organization = useOrganizationScope();
  const latest = useRef(0);
  const timer = useRef<ReturnType<typeof setTimeout>>();

  function choose(id: string | null) {
    // An admin's Platform or organization scope, or a workspace.
    setOpen(false);
    setQuery('');
    if (id == null || id === PLATFORM_SCOPE || orgs.some((o) => o.slug === id)) {
      chooseOrganizationScope(id);
    } else {
      chooseWorkspace(id);
    }
  }

  function search(q: string) {
    const request = ++latest.current;
    setLoading(true);
    searchWorkspaces(base, q).then((found) => {
      if (isMounted() && request === latest.current) {
        setOptions(found);
        setLoading(false);
      }
    }, () => {
      if (isMounted() && request === latest.current) {
        setLoading(false);
      }
    });
  }

  useEffect(() => {
    (async () => {
      const firstPage = await searchWorkspaces(base, '');
      const organizations = isAdmin
        ? await adminApi(base).organizations().catch(() => null)
        : [];
      const known = current ? firstPage.find((o) => o.value === current) : undefined;
      let resolved = known ?? null;
      if (current && !known) {
        resolved = await workspaceOption(base, current);
      }
      if (!isMounted()) {
        return;
      }
      setOrgs(isAdmin ? organizations ?? [] : []);
      setOptions(firstPage);
      setCurrentOption(resolved);
      const next = nextChoice({
        current, currentVisible: resolved != null, firstPage, isAdmin,
      });
      if (next && next.choose != null) {
        chooseWorkspace(next.choose);
        return;
      }
      // An admin without a workspace works in an organization: Platform (no
      // organization) or one that is gone moves to the first by name.
      if (isAdmin && organizations && (next || !current)) {
        const scope = adminScope(organizations, organization);
        if (scope) {
          chooseOrganizationScope(scope);
        } else if (next) {
          chooseOrganizationScope(organization);
        }
      } else if (next) {
        // A workspace that is gone, and none to move to: forget it.
        chooseOrganizationScope(isAdmin ? organization : null);
      }
    })().catch((e) => {
      if (isMounted()) {
        setError(e.message);
        setOptions([]);
      }
    });
    return () => {
      latest.current++;
      clearTimeout(timer.current);
    };
  }, [base, isAdmin]);

  if (error) {
    return (
      <Tooltip title={error}>
        <Typography.Text type="danger" style={{ color: '#ff7875' }}>
          Workspaces unavailable
        </Typography.Text>
      </Tooltip>
    );
  }

  const found = options || [];
  // The chosen workspace stays listed even when a search hides it.
  const pinned: Option[] = currentOption && !query.trim() && !found.some((o) => o.value === currentOption.value)
    ? [currentOption]
    : [];
  const q = query.trim().toLowerCase();
  // An organization's "All workspaces" row, while the search matches its name.
  const showsAll = (g: { organization: string; allValue: string | null }) => g.allValue != null
    && (!q || g.organization.toLowerCase().includes(q));
  const groups = dropdownGroups([...pinned, ...found].map((o) => ({ ...o, label: o.name })), orgs, isAdmin)
    .filter((g) => g.items.length || showsAll(g));
  // The chosen workspace, as found now (it may change without a reload).
  const shownCurrent = current
    ? [...found, ...(currentOption ? [currentOption] : [])].find((o) => o.value === current) ?? null
    : null;
  const scopeOrg = !current && isAdmin && organization ? orgs.find((o) => o.slug === organization) : undefined;
  const chosen = current ?? scopeOrg?.slug ?? null;

  let top: string | null = null;
  let main: string;
  if (options == null) {
    main = 'Loading…';
  } else if (shownCurrent) {
    top = shownCurrent.organization;
    main = shownCurrent.name;
  } else if (scopeOrg) {
    top = scopeOrg.name;
    main = 'All workspaces';
  } else {
    main = found.length === 0 && !isAdmin ? 'No workspace' : 'Choose a workspace';
  }

  function onQuery(q: string) {
    setQuery(q);
    clearTimeout(timer.current);
    timer.current = setTimeout(() => search(q), DEBOUNCE_MS);
  }

  return (
    <Popover
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        // Back to the first workspaces once the list is closed.
        if (!next && query) {
          setQuery('');
          clearTimeout(timer.current);
          search('');
        }
      }}
    >
      <PopoverTrigger asChild>
        <button
          type="button"
          data-testid="workspace-selector"
          disabled={options == null}
          aria-label={`Workspace: ${top ? `${top} / ` : ''}${main}`}
          className={cn(
            'tw:group tw:flex tw:h-9 tw:w-60 tw:items-center tw:gap-2 tw:rounded-lg tw:border tw:border-border tw:bg-background tw:px-2.5 tw:text-left',
            'tw:transition-[border-color,box-shadow,background-color] tw:duration-200 tw:hover:border-ring/60 tw:hover:bg-muted/50',
            'tw:focus-visible:outline-none tw:focus-visible:ring-2 tw:focus-visible:ring-ring/50 tw:disabled:cursor-wait tw:disabled:opacity-70',
            'tw:data-[state=open]:border-ring tw:data-[state=open]:ring-2 tw:data-[state=open]:ring-ring/20',
          )}
        >
          <span className="tw:grid tw:size-6 tw:shrink-0 tw:place-items-center tw:rounded-md tw:bg-primary/10 tw:text-primary">
            {scopeOrg && !current ? <Building2 className="tw:size-3.5" /> : <Layers className="tw:size-3.5" />}
          </span>
          <span className="tw:flex tw:min-w-0 tw:flex-1 tw:flex-col tw:leading-tight">
            {top ? <span className="tw:truncate tw:text-[10px] tw:uppercase tw:tracking-wide tw:text-muted-foreground">{top}</span> : null}
            <span className="tw:truncate tw:text-sm tw:font-medium tw:text-foreground">{main}</span>
          </span>
          {options == null || loading
            ? <Loader2 className="tw:size-4 tw:shrink-0 tw:animate-spin tw:text-muted-foreground" />
            : <ChevronDown className="tw:size-4 tw:shrink-0 tw:text-muted-foreground tw:transition-transform tw:duration-200 tw:group-data-[state=open]:rotate-180" />}
        </button>
      </PopoverTrigger>
      <PopoverContent align="end" className="tw:w-72 tw:p-0 tw:duration-200">
        <Command shouldFilter={false}>
          <CommandInput placeholder="Search workspaces…" value={query} onValueChange={onQuery} />
          <CommandList className="tw:max-h-80">
            <CommandEmpty>{loading ? 'Searching…' : 'No workspace found'}</CommandEmpty>
            {groups.map((g) => (
              <CommandGroup key={g.organization} heading={g.organization}>
                {showsAll(g) ? (
                  <CommandItem
                    value={`scope:${g.allValue}`}
                    data-current={chosen === g.allValue ? 'true' : undefined}
                    onSelect={() => choose(g.allValue!)}
                  >
                    <Building2 className="tw:text-muted-foreground" />
                    <span className="tw:flex-1">All workspaces</span>
                    <Check className={cn('tw:text-primary', chosen === g.allValue ? 'tw:opacity-100' : 'tw:opacity-0')} />
                  </CommandItem>
                ) : null}
                {g.items.map((w) => (
                  <CommandItem
                    key={w.value}
                    value={`ws:${w.value}`}
                    data-current={chosen === w.value ? 'true' : undefined}
                    onSelect={() => choose(w.value)}
                  >
                    <Layers className="tw:text-muted-foreground" />
                    <span className="tw:flex-1 tw:truncate">{w.label}</span>
                    <Check className={cn('tw:text-primary', chosen === w.value ? 'tw:opacity-100' : 'tw:opacity-0')} />
                  </CommandItem>
                ))}
              </CommandGroup>
            ))}
          </CommandList>
        </Command>
      </PopoverContent>
    </Popover>
  );
}
