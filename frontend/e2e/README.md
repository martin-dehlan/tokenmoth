# Browser e2e gate

Playwright specs that run the dashboard in a real browser, signed in as two e2e
accounts, against a stack with no production contact: a local Supabase, the
Rust API from `backend/` on a local database, and a production build of the
dashboard (`next build && next start`).

```bash
cd frontend
npx playwright install chromium   # once, or use the system Chrome (channel "chrome")
npm run e2e:stack                 # local Supabase on :55421 (Docker), writes .env.e2e.local
npm run e2e                       # builds and starts API (:18080) + app (:3100), runs the specs
npm run e2e:stop                  # stops the local Supabase
npm run e2e:reset                 # wipes the local Supabase (accounts made before the e2e marker)
```

`test-results/rows.txt` has one line per card row (pass/fail, the failed
assertions, the screenshots). `test-results/` and `playwright-report/` hold
session cookies: they are git-ignored and stay local.

## Sign-in without OAuth

The app signs in only with Google/GitHub. The setup (`auth.setup.ts`,
`session.ts`) mints a real session instead, with no test route, flag or password
in the app:

1. `auth.admin.createUser({ email, email_confirm: true, app_metadata: { e2e: true } })`
   with the local secret key. An existing account is reused only when it carries
   the `app_metadata.e2e` marker; without it, it is a real account and the setup
   stops. The marker is checked again on the `generateLink` user,
2. `auth.admin.generateLink({ type: "magiclink", email })` → `properties.hashed_token`,
3. `createServerClient` from `@supabase/ssr` with an in-memory cookie jar, then
   `auth.verifyOtp({ token_hash, type: "magiclink" })`,
4. the jar's cookies (`sb-<ref>-auth-token`, `base64-…`) go into the browser
   context host-only for the app's host (`url: BASE_URL`, as the app's own
   callback sets them) and are saved to `e2e/.auth/<account>.json`.

Because `@supabase/ssr` writes the cookies itself, name, chunking and encoding
match what `proxy.ts` and the server client read. The access token is an
ES256 JWT that the API verifies through the project's JWKS, as in production.

Each run resets the accounts' API data (`DELETE /v1/me`) and seeds it through
the real ingest path (`POST /v1/keys`, then `POST /v1/telemetry`).

### One real sign-in (S1–S5)

`auth-signin.spec.ts` signs in once through the app's own `/auth/callback`
(#298), from both entry points on the landing page: the "sign in" link and
`/login` (S1, lands on `/`) and the "Get your key" button (S2, lands on
`/onboarding`). The row clicks the app's GitHub button and answers its
authorize request with 204, so it reads the exact `redirectTo` the app built.
An email link stands in for the OAuth screen: `signInWithOtp` from
`@supabase/ssr` with that `redirectTo` writes the PKCE code verifier cookies,
the local Mailpit (`:55424`) catches the mail, and the browser opens its link.
A row fails when the code goes anywhere but `/auth/callback` on the starting
host, or when the visitor is not signed in there after that one attempt.

S3 starts two sign-ins in one cookie jar, as two tabs would, and finishes the
first one: the callback must use that flow's verifier (`sb_flow_id`, #299), not
the most recent one. S4 finishes a sign-in without a flow id (JS from before
#299), which falls back to the classic verifier. S5 signs in with
`next=/%09/evil.com` and must land on `/` of the same host (#302).

It covers the app side and the local stack's config. **It does not check
production's redirect list or Site URL**: those are Supabase dashboard
settings, and every host that serves the app must be on that list. Locally,
Supabase also accepts any callback on the Site URL's hostname (`127.0.0.1`).

Local `[auth.rate_limit] email_sent` is raised so reruns are not blocked; a
stack started before that change needs `npm run e2e:stop && npm run e2e:stack`.
Email sign-in refuses to run against anything but a loopback Supabase.

## Never production

`env.ts` runs only against an allow list: `E2E_BASE_URL`, `E2E_SUPABASE_URL`,
`E2E_API_URL`, `E2E_DATABASE_URL` and `E2E_MAILPIT_URL` must be loopback hosts (the local stack).
A hosted dev project joins the list (`DEV_SUPABASE_REFS`) once one exists. In
local mode it also refuses a frontend env file that `next build` would load
(`.env`, `.env.local`, `.env.production*`) when it names production or sets a
name the run does not override. `playwright.config.ts` sets every env value the
local app and API read, so nothing falls back to a production value.

## Evidence for an owner card

`node e2e/package-run.mjs <label>` copies the last run's step screenshots
(JPEG) and `rows.txt` to `e2e/runs/<date>-<label>/` (the local date), which is
committed. Every screenshot waits until no loading skeleton (`[data-skeleton]`)
is on screen. Only screenshots of
the e2e accounts belong there: never `test-results/`, traces or the HTML
report, which hold session cookies. When the run has card rows but no step
screenshot, the script fails and writes nothing.

`npm test` covers these scripts (`e2e/tools.test.mjs`), Windows paths included.
On Windows the screenshots stay PNG, because `sips` exists only on macOS.

A run against a preview needs a preview built against a non-production Supabase
project and a non-production API (production's preview env points at the
production API), and that project on the allow list. It is parked with #266;
its secret key is then read in memory, never from `.env.e2e`.
