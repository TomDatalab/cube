import { FormEvent, ReactNode, useEffect, useState } from 'react';
import { Building2, Loader2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/checkbox';
import { Input } from '@/components/ui/input';
import { Label } from '@/components/ui/label';
import { Tabs, TabsList, TabsTrigger } from '@/components/ui/tabs';
import {
  AccountError,
  accountsApi,
  AuthOptions,
  countdown,
  DEFAULT_OPTIONS,
  emailProblem,
  Invitation,
  passwordProblem,
  rememberAcrossOAuth,
} from '../../shared/accounts';
import { login, Session } from '../../shared/auth';
import {
  AuthCard, AuthShell, FieldError, FormError, OtpInput, PasswordInput, ProviderButtons,
} from './AuthParts';

type Props = {
  basePath: string;
  onLogin: (session: Session) => void;
  // What an OAuth sign-in came back with, when it failed.
  initialError?: string | null;
};

type Missing = { username?: string; password?: string };

/** What the form lacks before it can be sent: each empty field's message. */
export function missingFields(username: string, password: string): Missing {
  const missing: Missing = {};
  if (!username.trim()) {
    missing.username = 'Enter your e-mail or username';
  }
  if (!password) {
    missing.password = 'Enter your password';
  }
  return missing;
}

type Screen =
  | { kind: 'signin' }
  | { kind: 'signup' }
  | { kind: 'code'; purpose: 'signup' | 'reset'; email: string; expiresAt: number }
  | { kind: 'account'; ticket: string; email: string; invitations: Invitation[] }
  | { kind: 'forgot' }
  | { kind: 'newPassword'; ticket: string }
  | { kind: 'changed' };

// Seconds before "Resend code" works again.
const RESEND_WAIT = 30;
const CODE_MINUTES = 10;

function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

function Remember({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="tw:flex tw:items-center tw:gap-2">
      <Checkbox id="auth-remember" checked={checked} onCheckedChange={(v) => onChange(v === true)} />
      <Label htmlFor="auth-remember" className="tw:font-normal">Keep me signed in</Label>
    </div>
  );
}

export function InvitationCard({ invitation, action }: { invitation: Invitation; action?: ReactNode }) {
  const org = invitation.organization;
  return (
    <div className="tw:bg-background tw:flex tw:items-center tw:gap-3 tw:rounded-lg tw:border tw:p-3">
      {org.image ? (
        <img src={org.image} alt="" className="tw:size-9 tw:rounded-md tw:object-cover" />
      ) : (
        <span className="tw:bg-muted tw:flex tw:size-9 tw:items-center tw:justify-center tw:rounded-md">
          <Building2 className="tw:size-4" />
        </span>
      )}
      <div className="tw:min-w-0 tw:flex-1 tw:text-left">
        <div className="tw:truncate tw:text-sm tw:font-medium">{org.name}</div>
        <div className="tw:text-muted-foreground tw:truncate tw:text-xs">
          {invitation.workspace.name}
          {' · '}
          {invitation.role}
          {invitation.invitedBy ? ` · invited by ${invitation.invitedBy}` : ''}
        </div>
      </div>
      {action}
    </div>
  );
}

// With RBAC on, every user signs in here: with their e-mail or username and
// password, or a configured provider. New people sign up with an e-mailed
// code; a forgotten password is reset the same way.
export function LoginPage({ basePath, onLogin, initialError = null }: Props) {
  const api = accountsApi(basePath);
  const [options, setOptions] = useState<AuthOptions>(DEFAULT_OPTIONS);
  const [screen, setScreen] = useState<Screen>({ kind: 'signin' });
  const [error, setError] = useState<string | null>(initialError);
  const [notice, setNotice] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [remember, setRemember] = useState(false);

  // Sign in.
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [missing, setMissing] = useState<Missing>({});
  // Sign up and reset.
  const [email, setEmail] = useState('');
  const [emailError, setEmailError] = useState<string | null>(null);
  const [code, setCode] = useState('');
  const [name, setName] = useState('');
  const [newPassword, setNewPassword] = useState('');
  const [confirm, setConfirm] = useState('');
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [now, setNow] = useState(Date.now());
  const [resendAt, setResendAt] = useState(0);

  useEffect(() => {
    api.options().then(setOptions);
  }, [basePath]);

  useEffect(() => {
    if (screen.kind !== 'code') {
      return undefined;
    }
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [screen.kind]);

  function go(next: Screen) {
    setError(null);
    setNotice(null);
    setScreen(next);
  }

  async function run(work: () => Promise<void>): Promise<boolean> {
    setLoading(true);
    setError(null);
    setNotice(null);
    try {
      await work();
      return true;
    } catch (e) {
      setError(message(e));
      return false;
    } finally {
      setLoading(false);
    }
  }

  function provider(id: string) {
    rememberAcrossOAuth(remember);
    window.location.assign(api.oauthStartUrl(id, remember));
  }

  async function signIn(event: FormEvent) {
    event.preventDefault();
    const lacking = missingFields(username, password);
    setMissing(lacking);
    if (lacking.username || lacking.password) {
      return;
    }
    await run(async () => {
      onLogin(await login(basePath, username.trim(), password, remember));
    });
  }

  // Asks for a code; the deadline the server gave, or ten minutes from now.
  async function requestCode(purpose: 'signup' | 'reset', address: string): Promise<number> {
    const fallback = Date.now() + CODE_MINUTES * 60 * 1000;
    if (purpose === 'signup') {
      return Date.parse((await api.signupStart(address)).expiresAt) || fallback;
    }
    await api.forgot(address);
    return fallback;
  }

  async function sendCode(purpose: 'signup' | 'reset', event: FormEvent) {
    event.preventDefault();
    const problem = emailProblem(email);
    setEmailError(problem);
    if (problem) {
      return;
    }
    await run(async () => {
      const address = email.trim();
      const expiresAt = await requestCode(purpose, address);
      setCode('');
      setResendAt(Date.now() + RESEND_WAIT * 1000);
      setNow(Date.now());
      setScreen({ kind: 'code', purpose, email: address, expiresAt });
    });
  }

  async function resend() {
    if (screen.kind !== 'code') {
      return;
    }
    const sent = await run(async () => {
      const expiresAt = await requestCode(screen.purpose, screen.email);
      setCode('');
      setResendAt(Date.now() + RESEND_WAIT * 1000);
      setScreen({ ...screen, expiresAt });
    });
    if (sent) {
      setNotice('A new code is on its way.');
    }
  }

  async function checkCode(entered: string) {
    if (screen.kind !== 'code') {
      return;
    }
    setLoading(true);
    setError(null);
    setNotice(null);
    try {
      if (screen.purpose === 'signup') {
        const { ticket, invitations } = await api.signupVerify(screen.email, entered);
        setScreen({ kind: 'account', ticket, email: screen.email, invitations });
      } else {
        const { ticket } = await api.resetVerify(screen.email, entered);
        setScreen({ kind: 'newPassword', ticket });
      }
    } catch (e) {
      const left = e instanceof AccountError ? e.attemptsLeft : null;
      setError(left ? `${message(e)}. ${left} ${left === 1 ? 'try' : 'tries'} left.` : message(e));
      setCode('');
    } finally {
      setLoading(false);
    }
  }

  async function createAccount(event: FormEvent) {
    event.preventDefault();
    if (screen.kind !== 'account') {
      return;
    }
    const problem = passwordProblem(newPassword, confirm);
    setPasswordError(problem);
    if (!name.trim() || problem) {
      return;
    }
    await run(async () => {
      onLogin(await api.signupComplete(screen.ticket, name.trim(), newPassword, remember));
    });
  }

  async function resetPassword(event: FormEvent) {
    event.preventDefault();
    if (screen.kind !== 'newPassword') {
      return;
    }
    const problem = passwordProblem(newPassword, confirm);
    setPasswordError(problem);
    if (problem) {
      return;
    }
    await run(async () => {
      await api.reset(screen.ticket, newPassword);
      setNewPassword('');
      setConfirm('');
      setPassword('');
      setScreen({ kind: 'changed' });
    });
  }

  const spinner = loading && <Loader2 className="tw:animate-spin" />;

  const tabs = options.signup && (screen.kind === 'signin' || screen.kind === 'signup') && (
    <Tabs value={screen.kind} onValueChange={(v) => go({ kind: v as 'signin' | 'signup' })}>
      <TabsList className="tw:w-full">
        <TabsTrigger value="signin" className="tw:flex-1">Sign in</TabsTrigger>
        <TabsTrigger value="signup" className="tw:flex-1">Sign up</TabsTrigger>
      </TabsList>
    </Tabs>
  );

  const passwordFields = (
    <>
      <div className="tw:flex tw:flex-col tw:gap-2">
        <Label htmlFor="auth-new-password">Password</Label>
        <PasswordInput
          id="auth-new-password"
          autoComplete="new-password"
          value={newPassword}
          invalid={Boolean(passwordError)}
          onChange={(v) => {
            setNewPassword(v);
            setPasswordError(null);
          }}
        />
        <p className="tw:text-muted-foreground tw:m-0 tw:text-xs">At least 10 characters.</p>
      </div>
      <div className="tw:flex tw:flex-col tw:gap-2">
        <Label htmlFor="auth-confirm">Confirm password</Label>
        <PasswordInput
          id="auth-confirm"
          autoComplete="new-password"
          value={confirm}
          invalid={Boolean(passwordError)}
          onChange={(v) => {
            setConfirm(v);
            setPasswordError(null);
          }}
        />
        <FieldError message={passwordError} />
      </div>
    </>
  );

  const emailField = (id: string) => (
    <div className="tw:flex tw:flex-col tw:gap-2">
      <Label htmlFor={id}>E-mail</Label>
      <Input
        id={id}
        type="email"
        autoComplete="email"
        placeholder="name@example.com"
        autoFocus
        value={email}
        aria-invalid={Boolean(emailError)}
        onChange={(e) => {
          setEmail(e.target.value);
          setEmailError(null);
        }}
      />
      <FieldError message={emailError} />
    </div>
  );

  let card: JSX.Element;
  switch (screen.kind) {
    case 'signin':
      card = (
        <AuthCard
          title="Sign in"
          subtitle="Already have an account? Sign in to continue."
          footer={options.providers.length > 0
            ? <ProviderButtons options={options} verb="Sign in with" onPick={provider} />
            : undefined}
        >
          {tabs}
          <form className="tw:flex tw:flex-col tw:gap-4" onSubmit={signIn} noValidate>
            <div className="tw:flex tw:flex-col tw:gap-2">
              <Label htmlFor="login-username">E-mail or username</Label>
              <Input
                id="login-username"
                autoComplete="username"
                placeholder="name@example.com"
                autoFocus
                value={username}
                aria-invalid={Boolean(missing.username)}
                onChange={(e) => {
                  setUsername(e.target.value);
                  setMissing((m) => ({ ...m, username: undefined }));
                }}
              />
              <FieldError message={missing.username} />
            </div>
            <div className="tw:flex tw:flex-col tw:gap-2">
              <div className="tw:flex tw:items-center tw:justify-between">
                <Label htmlFor="login-password">Password</Label>
                <button
                  type="button"
                  className="tw:text-muted-foreground tw:hover:text-foreground tw:cursor-pointer tw:border-0 tw:bg-transparent tw:p-0 tw:text-sm tw:underline-offset-4 tw:hover:underline"
                  onClick={() => {
                    if (!emailProblem(username)) {
                      setEmail(username.trim());
                    }
                    go({ kind: 'forgot' });
                  }}
                >
                  Forgot your password?
                </button>
              </div>
              <PasswordInput
                id="login-password"
                autoComplete="current-password"
                value={password}
                invalid={Boolean(missing.password)}
                onChange={(v) => {
                  setPassword(v);
                  setMissing((m) => ({ ...m, password: undefined }));
                }}
              />
              <FieldError message={missing.password} />
            </div>
            <Remember checked={remember} onChange={setRemember} />
            <FormError message={error} />
            <Button type="submit" className="tw:w-full" disabled={loading}>
              {spinner}
              Sign in with e-mail
            </Button>
          </form>
        </AuthCard>
      );
      break;
    case 'signup':
      card = (
        <AuthCard
          title="Sign up"
          subtitle="Don't have an account yet? Sign up to continue."
          footer={options.providers.length > 0
            ? <ProviderButtons options={options} verb="Sign up with" onPick={provider} />
            : undefined}
        >
          {tabs}
          <form className="tw:flex tw:flex-col tw:gap-4" onSubmit={(e) => sendCode('signup', e)} noValidate>
            {emailField('signup-email')}
            <FormError message={error} />
            <Button type="submit" className="tw:w-full" disabled={loading}>
              {spinner}
              Continue with e-mail
            </Button>
          </form>
        </AuthCard>
      );
      break;
    case 'code': {
      const waiting = Math.max(0, Math.ceil((resendAt - now) / 1000));
      const expired = now >= screen.expiresAt;
      card = (
        <AuthCard
          title="Enter the verification code"
          subtitle={(
            <>
              We sent a code to
              {' '}
              <span className="tw:text-foreground">{screen.email}</span>
              {screen.purpose === 'reset' ? ', if it has an account.' : '.'}
            </>
          )}
          onBack={() => go({ kind: screen.purpose === 'signup' ? 'signup' : 'forgot' })}
          footer={(
            <Button type="button" variant="ghost" className="tw:w-full" disabled={loading || waiting > 0} onClick={resend}>
              {waiting > 0 ? `Resend code in ${waiting}s` : 'Resend code'}
            </Button>
          )}
        >
          <p className="tw:text-muted-foreground tw:m-0 tw:text-center tw:text-sm">
            {expired ? 'The code has expired. Ask for a new one.' : (
              <>
                The code expires in
                {' '}
                <strong className="tw:text-foreground">{countdown(screen.expiresAt, now)}</strong>
              </>
            )}
          </p>
          <OtpInput
            value={code}
            onChange={(v) => {
              setCode(v);
              setError(null);
            }}
            onComplete={checkCode}
            invalid={Boolean(error)}
            disabled={loading || expired}
          />
          {loading && (
            <div className="tw:text-muted-foreground tw:flex tw:justify-center">
              <Loader2 className="tw:size-4 tw:animate-spin" />
            </div>
          )}
          <FormError message={error} />
          {notice && <p className="tw:text-muted-foreground tw:m-0 tw:text-center tw:text-sm">{notice}</p>}
        </AuthCard>
      );
      break;
    }
    case 'account':
      card = (
        <AuthCard
          title="Create your account"
          subtitle={screen.invitations.length > 0
            ? 'We found a pending invitation for your e-mail to join:'
            : (
              <>
                Signing up as
                {' '}
                <span className="tw:text-foreground">{screen.email}</span>
              </>
            )}
        >
          {screen.invitations.map((inv) => <InvitationCard key={inv.id} invitation={inv} />)}
          <form className="tw:flex tw:flex-col tw:gap-4" onSubmit={createAccount} noValidate>
            <div className="tw:flex tw:flex-col tw:gap-2">
              <Label htmlFor="signup-name">Name</Label>
              <Input
                id="signup-name"
                autoComplete="name"
                autoFocus
                value={name}
                onChange={(e) => setName(e.target.value)}
              />
            </div>
            {passwordFields}
            <Remember checked={remember} onChange={setRemember} />
            <FormError message={error} />
            <Button type="submit" className="tw:w-full" disabled={loading || !name.trim()}>
              {spinner}
              Create account
            </Button>
          </form>
        </AuthCard>
      );
      break;
    case 'forgot':
      card = (
        <AuthCard
          title="Forgot your password?"
          subtitle="Enter your e-mail and we will send you a code to reset it."
          onBack={() => go({ kind: 'signin' })}
        >
          <form className="tw:flex tw:flex-col tw:gap-4" onSubmit={(e) => sendCode('reset', e)} noValidate>
            {emailField('forgot-email')}
            <FormError message={error} />
            <Button type="submit" className="tw:w-full" disabled={loading}>
              {spinner}
              Send code
            </Button>
          </form>
        </AuthCard>
      );
      break;
    case 'newPassword':
      card = (
        <AuthCard title="Choose a new password" subtitle="Every other session of your account will be signed out.">
          <form className="tw:flex tw:flex-col tw:gap-4" onSubmit={resetPassword} noValidate>
            {passwordFields}
            <FormError message={error} />
            <Button type="submit" className="tw:w-full" disabled={loading}>
              {spinner}
              Reset password
            </Button>
          </form>
        </AuthCard>
      );
      break;
    default:
      card = (
        <AuthCard title="Password changed" subtitle="You can now sign in with your new password.">
          <Button type="button" className="tw:w-full" onClick={() => go({ kind: 'signin' })}>
            Back to sign in
          </Button>
        </AuthCard>
      );
  }

  return <AuthShell options={options}>{card}</AuthShell>;
}
