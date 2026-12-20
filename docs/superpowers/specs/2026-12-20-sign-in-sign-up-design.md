# Sign in & Sign up: design

Source: Figma "Prototype/Sign In & Sign Up" (file JrkE7rsbPehe3iKumI9vmA, page 3813:28697).
The user asked for all of its flows, with every word in English and no third-party
brand (no Ouronova, no Petrobras, no Petrobras Sans): the product stays **Cube**.

## Decisions taken with the user (2026-12-20)

- **E-mail:** sent through an SMTP server the user already has (`CUBE_SMTP_*` in `.env`).
- **Sign up:** open to anyone. Someone with no invitation creates their own organization and owns it.
- **OAuth:** Google, Microsoft and GitHub are implemented now and configured later through `.env`. A provider's button appears only once that provider is configured.

## Screens (frontend, `pages/Login`)

Every screen shares one shell:
- the dark dot-grid background, drawn in CSS (no Figma image);
- a 400 px card;
- the Cube logo above the card;
- a footer "© <year> Cube" with Terms and Privacy links, each shown only when `CUBE_TERMS_URL` / `CUBE_PRIVACY_URL` is set.

The font stays the app's Inter, and colours come from the app's dark tokens.

1. **Sign in.** Tabs "Sign in | Sign up".
   - Fields: Email or username, and Password with an eye toggle. A "Forgot your password?" link sits by the password.
   - "Keep me signed in" checkbox, then "Sign in with email".
   - Configured provider buttons: "Sign in with Google", "Sign in with Microsoft", "Sign in with GitHub".
2. **Sign up.** One field, Email, and a "Continue with email" button, plus the provider buttons ("Sign up with …").
3. **Verification code.** "Enter the verification code" with "We sent a code to <email>".
   - The code is 6 digits in 3 pairs (OTP), with a live "The code expires in m:ss" countdown.
   - Actions: "Resend code" and back.
   - States: wrong code (error), resent (notice), success.
4. **Create your account.** Name, Password and Confirm password.
   - If the e-mail has pending invitations, they are listed: "We found a pending invitation for your e-mail to join:".
   - Button: "Create account".
5. **Welcome.** Shows "Welcome!", the e-mail, and each pending invitation with a "Join" button.
   - Text: "Need to change your account or organization? Contact your organization's administrator."
   - Link: "Use a different account" (signs out).
   - Shown after sign up or sign in when the user belongs to no organization and has invitations.
6. **Create your organization.**
   - Text: "You will be the owner of this organization and can add new members."
   - Fields: Organization name, Organization image (PNG/JPEG, at most 1 MB, optional), Industry (select) and Workspace name.
   - Button: "Finish setup". Shown when the user belongs to no organization and has no invitation, or chooses to create one.
7. **Setting up your workspace.** A spinner, a progress bar and steps ("Creating organization…", "Creating workspace…", "Almost there…").
   - Tip: "You can invite team members once you reach your dashboard."
   - Then the app opens.
8. **Forgot password.** Email, then "Send code".
9. **Reset code.** The same OTP screen as screen 3.
10. **New password.** New password and Confirm, with "Reset password".
11. **Password changed.** A success message with "Back to sign in".

Plus: inviting by e-mail from the workspace members UI (owner or manager), so that "Join" has something behind it.

## Server (cubeserver, RBAC on)

**Public routes**
- `GET /v1/auth/options` → `{signup, providers: [..], termsUrl, privacyUrl}`
- `POST /v1/auth/login` now also takes an e-mail instead of the username, and takes `remember`.
  - The TTL is `CUBE_RBAC_REMEMBER_TTL`, 30 days by default, instead of 12 h.
- Sign-up codes:
  - `POST /v1/auth/signup/start {email}` → 202 and a code e-mailed (for an e-mail that already has an account, it says so by mail, never in the answer).
  - `POST /v1/auth/signup/verify {email, code}` → `{ticket, invitations}`.
  - `POST /v1/auth/signup/complete {ticket, name, password, remember}` → a session, like login.
  - The username is derived from the e-mail's local part and made unique.
- Password reset:
  - `POST /v1/auth/password/forgot {email}` → always 202; a code is sent only if the account exists.
  - `POST /v1/auth/password/verify {email, code}` → `{ticket}`.
  - `POST /v1/auth/password/reset {ticket, newPassword}` → 204. It moves `password_changed_at`, so every older token stops working.
- OAuth:
  - `GET /v1/auth/oauth/:provider/start?remember=` → 302 to the provider, with state and PKCE kept server-side for 10 min.
  - `GET /v1/auth/oauth/:provider/callback` takes the provider's verified e-mail. It finds the user by that e-mail, or creates one (sign up is open). Then it 302s to the app with a one-time ticket.
  - `POST /v1/auth/oauth/exchange {ticket}` → a session.

**Authenticated routes**
- `GET /v1/me/invitations`.
- `POST /v1/invitations/:id/accept` makes the user a member of the workspace with the invited role.
- `POST /v1/onboarding/organization {name, industry, image, workspace}`: only for a user who owns and belongs to no organization. It creates the organization (owner = caller) and its first workspace.
- `GET/POST /v1/workspaces/:id/invitations {email, role}` and `DELETE /v1/invitations/:id`: need `manage` on the workspace.
  - When a code is not sent through SMTP, an invitation e-mail is sent too.

**Storage**
- New tables: `auth_codes` (e-mail, purpose, code hash, expiry, attempts), `auth_tickets` (one-time, short-lived), `invitations` (workspace, e-mail, role, inviter, status) and `oauth_states`.
- `organizations` gains `industry` and `image`.
- E-mail lookups are case-insensitive (an index on `lower(email)`).

**Codes**
- 6 random digits, stored as a keyed SHA-256.
- They last 10 minutes, allow 5 attempts, and can be resent after 30 s.
- At most 5 codes per e-mail per hour.

**SMTP**
- A small client inside cubeserver, on tokio-rustls, which is already in Cargo.lock.
- Port 465 uses implicit TLS; 587 and 25 use STARTTLS. AUTH is PLAIN/LOGIN.
- Variables: `CUBE_SMTP_HOST`, `CUBE_SMTP_PORT`, `CUBE_SMTP_USER`, `CUBE_SMTP_PASSWORD` and `CUBE_SMTP_FROM`.
- Without `CUBE_SMTP_HOST`, the code is written to the server log, for local tests only, with a warning at start.

**OAuth configuration**
- Per provider: `CUBE_OAUTH_<GOOGLE|MICROSOFT|GITHUB>_CLIENT_ID` and `_CLIENT_SECRET`.
- Microsoft also takes `CUBE_OAUTH_MICROSOFT_TENANT`, `common` by default.
- `CUBE_PUBLIC_URL` builds the callback URL.

## Non-goals

- No Ouronova or Petrobras brand, font or text.
- No support dialog: the design's "platform support" link becomes plain text.
- No account chooser mock screens: those belong to Google and Microsoft.

## Calls made while building (2026-12-20)

- **E-mails are not unique.** A unique index broke admins' ability to give several users one address (159 existing tests).
  - Sign up refuses an address that already has an account.
  - A sign-in by e-mail finds the oldest account with that address.
- **Organization image: 1 MB.** The JSON body limit of the server is 2 MB, and the image travels base64-encoded inside it.
- **Colours:** the screens are dark whatever the theme (`theme/auth-tokens.ts`). The accent is the Playground's own dark blue, and the dot grid is drawn in CSS. The Figma's green was not used.
- **Microsoft:** with the `common` tenant, only personal accounts are accepted, because Microsoft verifies their e-mail. Work accounts need `CUBE_OAUTH_MICROSOFT_TENANT` set to the organization's tenant.
- **OAuth sign-in:** it links to the account that has the provider's verified e-mail, or creates one when sign up allows it. A created account gets a password nobody knows; "Forgot your password?" sets one.
