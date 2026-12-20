import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  AccountError, accountsApi, codeDigits, countdown, emailProblem, passwordProblem,
  rememberAcrossOAuth, takeOAuthResult, takeRememberAcrossOAuth,
} from '../shared/accounts';
import { getSession } from '../shared/auth';

function answer(status: number, body?: unknown) {
  return Promise.resolve(new Response(body === undefined ? null : JSON.stringify(body), { status }));
}

const inAnHour = () => new Date(Date.now() + 3600_000).toISOString();

describe('account helpers', () => {
  it('checks e-mails and passwords like the server', () => {
    expect(emailProblem('')).toBe('Enter your e-mail');
    expect(emailProblem('ann')).toBe('Enter a valid e-mail address');
    expect(emailProblem(' ann@example.com ')).toBeNull();
    expect(passwordProblem('short', 'short')).toBe('Use at least 10 characters');
    expect(passwordProblem('a-long-password', 'other-password')).toBe('The passwords do not match');
    expect(passwordProblem('a-long-password', 'a-long-password')).toBeNull();
  });

  it('keeps only the digits of a typed or pasted code', () => {
    expect(codeDigits('12-34 56')).toBe('123456');
    expect(codeDigits('1234567')).toBe('123456');
    expect(codeDigits('ab')).toBe('');
  });

  it('counts down to the code expiry', () => {
    expect(countdown(10 * 60_000, 0)).toBe('10:00');
    expect(countdown(584_000, 0)).toBe('9:44');
    expect(countdown(0, 5_000)).toBe('0:00');
  });

  it('reads the OAuth answer once and takes it off the address', () => {
    const replace = vi.fn();
    const result = takeOAuthResult(
      { search: '?oauthTicket=abc&x=1', pathname: '/', hash: '#/build' },
      replace
    );
    expect(result).toEqual({ ticket: 'abc', error: null });
    expect(replace).toHaveBeenCalledWith('/?x=1#/build');
    expect(takeOAuthResult({ search: '', pathname: '/', hash: '' }, replace)).toEqual({ ticket: null, error: null });
    expect(takeOAuthResult({ search: '?oauthError=No%20account', pathname: '/', hash: '' }, replace).error)
      .toBe('No account');
  });

  it('remembers "keep me signed in" while away at the provider, once', () => {
    rememberAcrossOAuth(true);
    expect(takeRememberAcrossOAuth()).toBe(true);
    expect(takeRememberAcrossOAuth()).toBe(false);
  });
});

describe('account routes', () => {
  beforeEach(() => {
    sessionStorage.clear();
    localStorage.clear();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it('carries the tries left of a wrong code', async () => {
    vi.stubGlobal('fetch', vi.fn(() => answer(400, { error: 'The code is not correct', attemptsLeft: 3 })));
    const error = await accountsApi('/cube').signupVerify('ann@example.com', '000000').catch((e) => e);
    expect(error).toBeInstanceOf(AccountError);
    expect(error.message).toBe('The code is not correct');
    expect(error.attemptsLeft).toBe(3);
  });

  it('signs the new account in when the sign up completes', async () => {
    const fetchMock = vi.fn(() => answer(200, {
      token: 'jwt', expiresAt: inAnHour(), user: { id: 'u1', username: 'ann', needsOrganization: true },
    }));
    vi.stubGlobal('fetch', fetchMock);
    const session = await accountsApi('/cube').signupComplete('t', 'Ann', 'a-long-password', true);
    expect(fetchMock).toHaveBeenCalledWith('/cube/v1/auth/signup/complete', expect.objectContaining({
      method: 'POST',
      body: JSON.stringify({ ticket: 't', name: 'Ann', password: 'a-long-password', remember: true }),
    }));
    expect(session.user.needsOrganization).toBe(true);
    expect(getSession()?.token).toBe('jwt');
    expect(localStorage.getItem('cubePlaygroundSession')).toContain('jwt');
  });

  it('falls back to sign in only when the server has no options', async () => {
    vi.stubGlobal('fetch', vi.fn(() => answer(404, { error: 'Not found' })));
    expect(await accountsApi('/cube').options()).toEqual({
      signup: false, providers: [], termsUrl: null, privacyUrl: null,
    });
  });

  it('sends the session token with the signed-in routes', async () => {
    sessionStorage.setItem('cubePlaygroundSession', JSON.stringify({
      token: 'jwt', expiresAt: inAnHour(), user: { id: 'u1', username: 'ann' },
    }));
    const fetchMock = vi.fn(() => answer(200, { invitations: [] }));
    vi.stubGlobal('fetch', fetchMock);
    await accountsApi('/cube').myInvitations();
    expect(fetchMock).toHaveBeenCalledWith('/cube/v1/me/invitations', expect.objectContaining({
      headers: expect.objectContaining({ Authorization: 'jwt' }),
    }));
  });

  it('knows whether the user may create an organization (older servers: yes)', async () => {
    vi.stubGlobal('fetch', vi.fn(() => answer(200, {
      token: 'jwt', expiresAt: inAnHour(), user: { id: 'u1', username: 'ann', canCreateOrganization: false },
    })));
    expect((await accountsApi('/cube').signupComplete('t', 'Ann', 'a-long-password', false)).user.canCreateOrganization).toBe(false);
    vi.stubGlobal('fetch', vi.fn(() => answer(200, {
      token: 'jwt', expiresAt: inAnHour(), user: { id: 'u1', username: 'ann' },
    })));
    expect((await accountsApi('/cube').signupComplete('t', 'Ann', 'a-long-password', false)).user.canCreateOrganization).toBe(true);
  });

  it('asks the server whether the user still has no organization', async () => {
    sessionStorage.setItem('cubePlaygroundSession', JSON.stringify({
      token: 'jwt', expiresAt: inAnHour(), user: { id: 'u1', username: 'ann' },
    }));
    const fetchMock = vi.fn(() => answer(200, { organizations: [{ id: 'o1' }] }));
    vi.stubGlobal('fetch', fetchMock);
    expect(await accountsApi('/cube').hasOrganization()).toBe(true);
    expect(fetchMock).toHaveBeenCalledWith('/cube/v1/organizations?limit=1', expect.anything());
    vi.stubGlobal('fetch', vi.fn(() => answer(200, { organizations: [] })));
    expect(await accountsApi('/cube').hasOrganization()).toBe(false);
  });
});
