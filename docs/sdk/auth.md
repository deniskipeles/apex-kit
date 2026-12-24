# Authentication

`apex.auth` covers password login, registration, email verification, profile reads and
updates, OAuth redirects and password recovery. The client holds the JWT in memory: `login`,
`register` and `getMe` store it, and it is attached as `Authorization: Bearer <token>` to every
later request on that instance (and to clients made from it with `tenant()`/`sandbox()`).

Persistence is your job — see [Keeping a session across reloads](#keeping-a-session-across-reloads).

## Methods

| Method | Endpoint | Returns |
| --- | --- | --- |
| `listRoles()` | `GET /auth/roles` | `{ roles: string[] }` |
| `login(email, password)` | `POST /auth/login` | `AuthResponse` |
| `register(email, password, metadata = {}, role?)` | `POST /auth/register` | `AuthResponse` |
| `getMe()` | `GET /auth/me` | `User` |
| `updateMeMetadata(metadata?)` | `PATCH /auth/me` | `User` |
| `logout()` | — (local only) | `void` |
| `loginWithGithub(redirectTo?)` | `GET /api/v1/auth/github` | redirects the browser |
| `loginWithGoogle(redirectTo?)` | `GET /api/v1/auth/google` | redirects the browser |
| `verifyEmail(token)` | `GET /auth/verify?token=...` | plain-text server message |
| `resendVerification(email)` | `POST /auth/verify/resend` | `null` |
| `requestPasswordReset(email)` | `POST /auth/request-password-reset` | `{ success, message }` |
| `confirmPasswordReset(token, newPassword)` | `POST /auth/confirm-password-reset` | `{ success, message }` |

## Login and registration

```ts
const session = await apex.auth.login('user@example.com', 'password123');
console.log(session.token, session.user.scope);   // JWT + 'root' | 'tenant:<id>' | 'sandbox:<id>'

apex.getToken();   // the same JWT
apex.getUser();    // the user object
apex.scope;        // re-derived from user.scope
```

`login()` and `getMe()` re-derive the client scope from `user.scope`. `register()` stores the
token and user but does **not** re-derive the scope, because a fresh account always belongs to
the scope that registered it.

```ts
await apex.auth.register('new@example.com', 'password123', { full_name: 'Ada' });
```

| Parameter | Meaning |
| --- | --- |
| `password` | Omit to create a user without a password (invite/OAuth-only flows) |
| `metadata` | Arbitrary JSON stored on the user, default `{}` |
| `role` | Optional role name; omit to let the server default apply |

The same endpoint backs `apex.admins.registerUser()`, which is what you call when another
admin creates accounts — see [admin-system.md](admin-system.md#users).

## Email verification

Verification is opt-in server-side (a setting decides whether unverified users are blocked).
When it is on, new users receive a token-bearing link; your page reads the token and confirms
it:

```ts
// https://app.example.com/verify?token=9b2c...
const message = await apex.auth.verifyEmail(new URLSearchParams(location.search).get('token')!);

await apex.auth.resendVerification('user@example.com');   // if the mail never arrived
```

`verifyEmail` resolves to the human-readable string the server writes, not JSON.

## Identity and profile

```ts
const me = await apex.auth.getMe();                       // GET /auth/me
const updated = await apex.auth.updateMeMetadata({ full_name: 'Ada L.' });
```

`updateMeMetadata` replaces the `metadata` object (it is not a deep merge) and refreshes both
`apex.getUser()` and the scope.

## Logout

```ts
apex.auth.logout();   // synchronous: clears the in-memory token and user
```

There is no server round-trip — the JWT stays valid until it expires. If you stored it
yourself, delete your copy in the same tick.

## OAuth (GitHub / Google)

```ts
apex.auth.loginWithGithub('/dashboard');   // redirect_to is optional
apex.auth.loginWithGoogle('/dashboard');
```

These set `window.location.href` to `{baseUrl}/api/v1/auth/{provider}?redirect_to=...`, so they
only work in a browser and never return a promise. Your server's OAuth callback issues the
session; the usual pattern is a callback page that reads the token from the redirect and hands
it to the SDK:

```ts
const token = new URLSearchParams(location.search).get('token');
if (token) apex.setToken(token);          // pass a User as the 2nd argument to restore the scope
```

For non-browser clients use `login()` with a password, or send an API key header instead:

```ts
apex.setHeader('x-api-key', process.env.APEXKIT_KEY!);   // see admin-system.md#api-keys
```

## Password resets

```ts
// Step 1 — user submits their email
await apex.auth.requestPasswordReset('user@example.com');

// Step 2 — user opens the mailed link, your page reads ?token=...
await apex.auth.confirmPasswordReset(token, 'new-password');
```

Both calls resolve `{ success, message }`. `requestPasswordReset` answers the same way whether
or not the address exists, so do not treat it as an account-existence check.

## Roles

```ts
const { roles } = await apex.auth.listRoles();   // e.g. ['admin', 'user']
```

Public endpoint used by signup forms and the admin UI's role picker. Creating a role is an
admin operation (`apex.admins.updateUser(id, undefined, undefined, 'editor')`).

## Keeping a session across reloads

The SDK does not touch storage. Store the token where your threat model allows and restore it
on boot:

```ts
// after login
localStorage.setItem('apex_token', session.token);

// on boot
const stored = localStorage.getItem('apex_token');
if (stored) {
  apex.setToken(stored);
  try {
    await apex.auth.getMe();              // validates the token and restores the scope
  } catch {
    apex.auth.logout();
    localStorage.removeItem('apex_token');
  }
}
```

`setToken(token, user)` skips the round-trip when you already have the user object cached.

## Types

```ts
interface AuthResponse {
  token: string;
  user: User;
}

interface User {
  id: string;
  email: string;
  role: string;
  scope: string;                       // 'root' | 'tenant:<id>' | 'sandbox:<id>'
  metadata?: Record<string, any>;
  last_active?: string;
  [key: string]: any;                  // server may add fields
}
```

Full list in [types.md](types.md).
