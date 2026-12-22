// The server's account routes (sign up with an e-mailed code, password
// reset, OAuth sign-in, invitations, a new user's first organization), and
// the small rules the sign-in screens share.

import { authHeaders, saveSession, Session } from './auth';

export type AuthOptions = {
  signup: boolean;
  providers: { id: string; label: string }[];
  termsUrl: string | null;
  privacyUrl: string | null;
};

export type Invitation = {
  id: string;
  role: string;
  workspace: { id: string; name: string };
  organization: { id: string; name: string; image: string | null };
  invitedBy: string | null;
};

// A refusal, with what the server added: tries left for a code, seconds to
// wait before another one.
export class AccountError extends Error {
  status: number;

  attemptsLeft: number | null;

  retryAfter: number | null;

  constructor(status: number, body: any) {
    super(body?.error || `Request failed (${status})`);
    this.status = status;
    this.attemptsLeft = typeof body?.attemptsLeft === 'number' ? body.attemptsLeft : null;
    this.retryAfter = typeof body?.retryAfter === 'number' ? body.retryAfter : null;
  }
}

async function call(basePath: string, method: string, path: string, body?: unknown, signedIn = false) {
  const response = await fetch(`${basePath}${path}`, {
    method,
    headers: {
      ...(body === undefined ? {} : { 'Content-Type': 'application/json' }),
      ...(signedIn ? authHeaders() : {}),
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  let json: any = null;
  try {
    json = await response.json();
  } catch {
    // 202 and 204 carry nothing.
  }
  if (!response.ok) {
    throw new AccountError(response.status, json);
  }
  return json;
}

export const DEFAULT_OPTIONS: AuthOptions = {
  signup: false,
  providers: [],
  termsUrl: null,
  privacyUrl: null,
};

export function accountsApi(basePath: string) {
  return {
    // Older servers have no options: sign in only.
    options: async (): Promise<AuthOptions> => {
      try {
        return { ...DEFAULT_OPTIONS, ...(await call(basePath, 'GET', '/v1/auth/options')) };
      } catch {
        return DEFAULT_OPTIONS;
      }
    },
    signupStart: (email: string): Promise<{ expiresAt: string }> => (
      call(basePath, 'POST', '/v1/auth/signup/start', { email })
    ),
    signupVerify: (email: string, code: string): Promise<{ ticket: string; invitations: Invitation[] }> => (
      call(basePath, 'POST', '/v1/auth/signup/verify', { email, code })
    ),
    signupComplete: async (
      ticket: string, name: string, password: string, remember: boolean
    ): Promise<Session> => saveSession(
      await call(basePath, 'POST', '/v1/auth/signup/complete', { ticket, name, password, remember }),
      remember
    ),
    forgot: (email: string): Promise<void> => call(basePath, 'POST', '/v1/auth/password/forgot', { email }),
    resetVerify: (email: string, code: string): Promise<{ ticket: string }> => (
      call(basePath, 'POST', '/v1/auth/password/verify', { email, code })
    ),
    reset: (ticket: string, newPassword: string): Promise<void> => (
      call(basePath, 'POST', '/v1/auth/password/reset', { ticket, newPassword })
    ),
    oauthStartUrl: (provider: string, remember: boolean) => (
      `${basePath}/v1/auth/oauth/${encodeURIComponent(provider)}/start?remember=${remember}`
    ),
    // The ticket comes back once; the session is kept like a password
    // sign-in's (`remember` was chosen before leaving for the provider).
    oauthExchange: async (ticket: string, remember: boolean): Promise<Session> => saveSession(
      await call(basePath, 'POST', '/v1/auth/oauth/exchange', { ticket }),
      remember
    ),
    // The session may be older than a membership an admin gave since.
    hasOrganization: async (): Promise<boolean> => (
      ((await call(basePath, 'GET', '/v1/organizations?limit=1', undefined, true)).organizations ?? []).length > 0
    ),
    myInvitations: async (): Promise<Invitation[]> => (
      (await call(basePath, 'GET', '/v1/me/invitations', undefined, true)).invitations
    ),
    accept: (id: string): Promise<{ workspace: { id: string; name: string }; organizationId: string }> => (
      call(basePath, 'POST', `/v1/invitations/${encodeURIComponent(id)}/accept`, {}, true)
    ),
    createOrganization: (org: {
      name: string; industry?: string; image?: string; workspace: string;
    }): Promise<{ organization: { id: string; slug: string; name: string }; workspace: { id: string; name: string } }> => (
      call(basePath, 'POST', '/v1/onboarding/organization', org, true)
    ),
    workspaceInvitations: async (ws: string): Promise<{ id: string; email: string; role: string; createdAt: string }[]> => (
      (await call(basePath, 'GET', `/v1/workspaces/${encodeURIComponent(ws)}/invitations`, undefined, true)).invitations
    ),
    invite: (ws: string, email: string, role: string) => (
      call(basePath, 'POST', `/v1/workspaces/${encodeURIComponent(ws)}/invitations`, { email, role }, true)
    ),
    withdraw: (id: string): Promise<void> => (
      call(basePath, 'DELETE', `/v1/invitations/${encodeURIComponent(id)}`, undefined, true)
    ),
  };
}

export const MIN_PASSWORD_LENGTH = 10;

const EMAIL = /^[^\s@<>()[\],;:"\\]+@[^\s@<>()[\],;:"\\]+\.[^\s@<>()[\],;:"\\]+$/;

export function emailProblem(email: string): string | null {
  if (!email.trim()) {
    return 'Enter your e-mail';
  }
  return EMAIL.test(email.trim()) ? null : 'Enter a valid e-mail address';
}

export function passwordProblem(password: string, confirm: string): string | null {
  if (password.length < MIN_PASSWORD_LENGTH) {
    return `Use at least ${MIN_PASSWORD_LENGTH} characters`;
  }
  return password === confirm ? null : 'The passwords do not match';
}

// The digits of a typed or pasted code, at most `length` of them.
export function codeDigits(text: string, length = 6): string {
  return text.replace(/\D/g, '').slice(0, length);
}

// "9:44" for what is left until `deadline`; "0:00" once it passed.
export function countdown(deadline: number, now: number): string {
  const left = Math.max(0, Math.ceil((deadline - now) / 1000));
  return `${Math.floor(left / 60)}:${String(left % 60).padStart(2, '0')}`;
}

// What the server sends the browser back with after an OAuth sign-in:
// `?oauthTicket=` or `?oauthError=`, read once and taken off the address.
export function takeOAuthResult(
  location: { search: string; pathname: string; hash: string } = window.location,
  replace: (url: string) => void = (url) => window.history.replaceState(null, '', url)
): { ticket: string | null; error: string | null } {
  const params = new URLSearchParams(location.search);
  const ticket = params.get('oauthTicket');
  const error = params.get('oauthError');
  if (ticket != null || error != null) {
    params.delete('oauthTicket');
    params.delete('oauthError');
    const rest = params.toString();
    replace(`${location.pathname}${rest ? `?${rest}` : ''}${location.hash}`);
  }
  return { ticket, error };
}

// "Keep me signed in" while the browser is away at the provider.
const REMEMBER_KEY = 'cubeOAuthRemember';

export function rememberAcrossOAuth(remember: boolean) {
  try {
    window.sessionStorage.setItem(REMEMBER_KEY, remember ? '1' : '0');
  } catch {
    // Blocked: the session will last as long as the tab.
  }
}

export function takeRememberAcrossOAuth(): boolean {
  try {
    const value = window.sessionStorage.getItem(REMEMBER_KEY) === '1';
    window.sessionStorage.removeItem(REMEMBER_KEY);
    return value;
  } catch {
    return false;
  }
}

export const INDUSTRIES = [
  'Agriculture',
  'Construction',
  'Consulting',
  'Education',
  'Energy',
  'Financial services',
  'Government',
  'Healthcare',
  'Manufacturing',
  'Media',
  'Mining',
  'Oil & gas',
  'Retail',
  'Technology',
  'Telecommunications',
  'Transportation & logistics',
  'Utilities',
  'Other',
];

export const MAX_IMAGE_BYTES = 1024 * 1024;

// A PNG or JPEG file as a data: URL, or why it cannot be one.
export function readImage(file: File): Promise<string> {
  if (!['image/png', 'image/jpeg'].includes(file.type)) {
    return Promise.reject(new Error('Use a PNG or JPEG image'));
  }
  if (file.size > MAX_IMAGE_BYTES) {
    return Promise.reject(new Error('The image must be at most 1 MB'));
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error('The image could not be read'));
    reader.readAsDataURL(file);
  });
}
