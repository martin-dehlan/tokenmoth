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
```

`test-results/rows.txt` has one line per card row (pass/fail, the failed
assertions, the screenshots). `test-results/` and `playwright-report/` hold
session cookies: they are git-ignored and stay local.

## Sign-in without OAuth

The app signs in only with Google/GitHub. The setup (`auth.setup.ts`,
`session.ts`) mints a real session instead, with no test route, flag or password
in the app:

1. `auth.admin.createUser({ email, email_confirm: true })` with the local
   service-role key,
2. `auth.admin.generateLink({ type: "magiclink", email })` → `properties.hashed_token`,
3. `createServerClient` from `@supabase/ssr` with an in-memory cookie jar, then
   `auth.verifyOtp({ token_hash, type: "magiclink" })`,
4. the jar's cookies (`sb-<ref>-auth-token`, `base64-…`) go into the browser
   context for the app's host and are saved to `e2e/.auth/<account>.json`.

Because `@supabase/ssr` writes the cookies itself, name, chunking and encoding
match what `middleware.ts` and the server client read. The access token is an
ES256 JWT that the API verifies through the project's JWKS, as in production.

Each run resets the accounts' API data (`DELETE /v1/me`) and seeds it through
the real ingest path (`POST /v1/keys`, then `POST /v1/telemetry`).

## Never production

`env.ts` refuses to start when `E2E_BASE_URL`, `E2E_SUPABASE_URL` or
`E2E_API_URL` names tokenmoth.com, an onrender.com host or the production
Supabase project, or when `E2E_DATABASE_URL` is a hosted Supabase database. In
local mode it also refuses a frontend env file that `next build` would load
(`.env`, `.env.local`, `.env.production*`) when it names production or sets a
name the run does not override. `playwright.config.ts` sets every env value the
local app and API read, so nothing falls back to a production value.

## Evidence for an owner card

`node e2e/package-run.mjs <label>` copies the last run's step screenshots
(JPEG) and `rows.txt` to `e2e/runs/<date>-<label>/`, which is committed. Every
screenshot waits until no loading skeleton is on screen. Only screenshots of
the e2e accounts belong there: never `test-results/`, traces or the HTML
report, which hold session cookies.

A run against a preview (`E2E_BASE_URL` in `.env.e2e`) needs a preview built
against a non-production Supabase project and a non-production API; production's
preview env points at the production API. See `.env.e2e.example`.
