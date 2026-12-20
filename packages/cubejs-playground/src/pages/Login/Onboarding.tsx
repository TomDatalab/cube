import { FormEvent, useEffect, useRef, useState } from 'react';
import { Building2, Lightbulb, Loader2, Upload } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import {
  Select, SelectContent, SelectItem, SelectTrigger, SelectValue,
} from '@/components/ui/select';
import {
  accountsApi, AuthOptions, DEFAULT_OPTIONS, INDUSTRIES, Invitation, readImage,
} from '../../shared/accounts';
import { logout, markOrganized, Session, setWorkspace } from '../../shared/auth';
import { AUTH_TOKENS } from '../../theme/auth-tokens';
import { AuthCard, AuthShell, FieldError, FormError } from './AuthParts';
import { InvitationCard } from './LoginPage';

type Props = {
  basePath: string;
  session: Session;
  // Where the app goes next: by default, a reload into the new workspace.
  onDone?: (workspace: string) => void;
};

type Step = 'loading' | 'welcome' | 'create' | 'waiting' | 'setup';

const SETUP_STEPS = ['Creating your organization…', 'Creating your workspace…', 'Getting things ready…'];

function finish(workspace: string) {
  markOrganized();
  setWorkspace(workspace);
  window.location.reload();
}

// A signed-in user who belongs to no organization: join one they were invited
// to, or create their own and own it.
export function Onboarding({ basePath, session, onDone = finish }: Props) {
  const api = accountsApi(basePath);
  const [options, setOptions] = useState<AuthOptions>(DEFAULT_OPTIONS);
  const [step, setStep] = useState<Step>('loading');
  const [invitations, setInvitations] = useState<Invitation[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [joining, setJoining] = useState<string | null>(null);

  const [name, setName] = useState('');
  const [industry, setIndustry] = useState('');
  const [image, setImage] = useState<string | null>(null);
  const [imageError, setImageError] = useState<string | null>(null);
  const [workspace, setWorkspaceName] = useState('');
  const [progress, setProgress] = useState(0);
  const file = useRef<HTMLInputElement | null>(null);

  const canCreate = session.user.canCreateOrganization !== false;
  const alone = canCreate ? 'create' : 'waiting';

  async function look() {
    setStep('loading');
    // An admin may have added the user to a workspace since this session began.
    if (await api.hasOrganization().catch(() => false)) {
      markOrganized();
      window.location.reload();
      return;
    }
    try {
      const list = await api.myInvitations();
      setInvitations(list);
      setStep(list.length > 0 ? 'welcome' : alone);
    } catch {
      setStep(alone);
    }
  }

  useEffect(() => {
    api.options().then(setOptions);
    look();
  }, [basePath]);

  // The bar moves on while the server works, and fills once it is done.
  useEffect(() => {
    if (step !== 'setup') {
      return undefined;
    }
    const timer = window.setInterval(() => setProgress((p) => Math.min(p + 7, 90)), 250);
    return () => window.clearInterval(timer);
  }, [step]);

  async function settle(work: () => Promise<string>) {
    setError(null);
    setProgress(5);
    setStep('setup');
    const started = Date.now();
    try {
      const ws = await work();
      // Long enough to read what happens.
      await new Promise((r) => { window.setTimeout(r, Math.max(0, 1800 - (Date.now() - started))); });
      setProgress(100);
      await new Promise((r) => { window.setTimeout(r, 300); });
      onDone(ws);
    } catch (e: any) {
      setError(e.message);
      setStep(invitations.length > 0 && joining ? 'welcome' : alone);
      setJoining(null);
    }
  }

  async function join(invitation: Invitation) {
    setJoining(invitation.id);
    await settle(async () => (await api.accept(invitation.id)).workspace.id);
  }

  async function create(event: FormEvent) {
    event.preventDefault();
    if (!name.trim() || !workspace.trim()) {
      return;
    }
    await settle(async () => (await api.createOrganization({
      name: name.trim(),
      industry: industry || undefined,
      image: image ?? undefined,
      workspace: workspace.trim(),
    })).workspace.id);
  }

  function signOut() {
    logout();
    window.location.reload();
  }

  const email = session.user.email || session.user.username;
  let card: JSX.Element;
  if (step === 'loading') {
    card = (
      <AuthCard title="Welcome!">
        <div className="tw:text-muted-foreground tw:flex tw:justify-center"><Loader2 className="tw:animate-spin" /></div>
      </AuthCard>
    );
  } else if (step === 'welcome') {
    card = (
      <AuthCard
        title="Welcome!"
        subtitle={(
          <>
            <span className="tw:text-foreground tw:block tw:text-base">{email}</span>
            We found a pending invitation for your e-mail to join:
          </>
        )}
        footer={(
          <>
            <p className="tw:text-muted-foreground tw:m-0 tw:text-sm">
              Need to change your account or organization? Contact your organization&apos;s administrator
              {canCreate ? ', or create an organization of your own.' : '.'}
            </p>
            <div className="tw:flex tw:gap-2">
              {canCreate && (
                <Button type="button" variant="ghost" className="tw:flex-1" onClick={() => { setError(null); setStep('create'); }}>
                  Create an organization
                </Button>
              )}
              <Button type="button" variant="ghost" className="tw:flex-1" onClick={signOut}>
                Use a different account
              </Button>
            </div>
          </>
        )}
      >
        {invitations.map((inv) => (
          <InvitationCard
            key={inv.id}
            invitation={inv}
            action={(
              <Button size="sm" disabled={joining != null} onClick={() => join(inv)}>
                {joining === inv.id && <Loader2 className="tw:animate-spin" />}
                Join
              </Button>
            )}
          />
        ))}
        <FormError message={error} />
      </AuthCard>
    );
  } else if (step === 'waiting') {
    card = (
      <AuthCard
        title="Welcome!"
        subtitle={(
          <>
            <span className="tw:text-foreground tw:block tw:text-base">{email}</span>
            You are not in any workspace yet. Ask your organization&apos;s administrator to add you
            or to invite this e-mail.
          </>
        )}
        footer={(
          <Button type="button" variant="ghost" className="tw:w-full" onClick={signOut}>
            Use a different account
          </Button>
        )}
      >
        <Button type="button" className="tw:w-full" onClick={look}>Check again</Button>
      </AuthCard>
    );
  } else if (step === 'create') {
    card = (
      <AuthCard
        title="Create your organization"
        subtitle="You will be the owner of this organization and can add new members."
        onBack={invitations.length > 0 ? () => { setError(null); setStep('welcome'); } : undefined}
        footer={invitations.length > 0 ? undefined : (
          <Button type="button" variant="ghost" className="tw:w-full" onClick={signOut}>
            Use a different account
          </Button>
        )}
      >
        <form className="tw:flex tw:flex-col tw:gap-4" onSubmit={create} noValidate>
          <h2 className="tw:m-0 tw:text-sm tw:font-medium">Organization</h2>
          <div className="tw:flex tw:flex-col tw:gap-2">
            <Label htmlFor="org-name">Organization name</Label>
            <Input id="org-name" autoFocus value={name} placeholder="Acme" onChange={(e) => setName(e.target.value)} />
          </div>
          <div className="tw:flex tw:flex-col tw:gap-2">
            <Label>Organization image</Label>
            <div className="tw:flex tw:items-center tw:gap-3">
              {image ? (
                <img src={image} alt="" className="tw:size-10 tw:rounded-full tw:object-cover" />
              ) : (
                <span className="tw:bg-muted tw:flex tw:size-10 tw:items-center tw:justify-center tw:rounded-full">
                  <Building2 className="tw:size-4" />
                </span>
              )}
              <Button type="button" variant="outline" size="sm" onClick={() => file.current?.click()}>
                <Upload />
                Upload image
              </Button>
              {image && (
                <Button type="button" variant="ghost" size="sm" onClick={() => setImage(null)}>Remove</Button>
              )}
              <input
                ref={file}
                type="file"
                accept="image/png,image/jpeg"
                className="tw:hidden"
                aria-label="Organization image"
                onChange={async (e) => {
                  const picked = e.target.files?.[0];
                  e.target.value = '';
                  if (!picked) {
                    return;
                  }
                  try {
                    setImage(await readImage(picked));
                    setImageError(null);
                  } catch (err: any) {
                    setImageError(err.message);
                  }
                }}
              />
            </div>
            <p className="tw:text-muted-foreground tw:m-0 tw:text-xs">PNG or JPEG, up to 1 MB.</p>
            <FieldError message={imageError} />
          </div>
          <div className="tw:flex tw:flex-col tw:gap-2">
            <Label htmlFor="org-industry">Industry</Label>
            <Select value={industry} onValueChange={setIndustry}>
              <SelectTrigger id="org-industry" className="tw:w-full">
                <SelectValue placeholder="Choose an industry" />
              </SelectTrigger>
              <SelectContent data-theme="dark" style={AUTH_TOKENS as any}>
                {INDUSTRIES.map((i) => <SelectItem key={i} value={i}>{i}</SelectItem>)}
              </SelectContent>
            </Select>
          </div>
          <h2 className="tw:m-0 tw:mt-2 tw:text-sm tw:font-medium">Workspace</h2>
          <div className="tw:flex tw:flex-col tw:gap-2">
            <Label htmlFor="org-workspace">Workspace name</Label>
            <Input
              id="org-workspace"
              value={workspace}
              placeholder="Analytics"
              onChange={(e) => setWorkspaceName(e.target.value)}
            />
          </div>
          <FormError message={error} />
          <Button type="submit" className="tw:w-full" disabled={!name.trim() || !workspace.trim()}>
            Finish setup
          </Button>
        </form>
      </AuthCard>
    );
  } else {
    const at = Math.min(SETUP_STEPS.length - 1, Math.floor((progress / 100) * SETUP_STEPS.length));
    card = (
      <AuthCard title="We are preparing your workspace" subtitle="This takes a few seconds. Do not close this page.">
        <div className="tw:text-muted-foreground tw:flex tw:justify-center"><Loader2 className="tw:animate-spin" /></div>
        <div className="tw:flex tw:flex-col tw:gap-2">
          <p className="tw:m-0 tw:text-center tw:text-sm">{joining ? 'Joining the workspace…' : SETUP_STEPS[at]}</p>
          <div
            className="tw:bg-muted tw:h-2 tw:overflow-hidden tw:rounded-full"
            role="progressbar"
            aria-valuemin={0}
            aria-valuemax={100}
            aria-valuenow={progress}
          >
            <div className="tw:bg-primary tw:h-full tw:transition-all tw:duration-300" style={{ width: `${progress}%` }} />
          </div>
        </div>
        <div className="tw:text-muted-foreground tw:flex tw:items-start tw:gap-2 tw:rounded-lg tw:border tw:p-3 tw:text-sm">
          <Lightbulb className="tw:mt-0.5 tw:size-4 tw:shrink-0" />
          You can invite team members once you reach your workspace.
        </div>
      </AuthCard>
    );
  }

  return <AuthShell options={options}>{card}</AuthShell>;
}
