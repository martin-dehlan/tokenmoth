// Sign-in for e2e accounts without the OAuth screen.
//
// The app signs in only with Google/GitHub and keeps the session in
// @supabase/ssr cookies. The setup mints a real session for an e2e account and
// lets @supabase/ssr itself write the cookies, so their name, chunking and
// encoding are exactly what the app's proxy.ts and server client read:
//
//   1. admin.createUser (email confirmed, no password, app_metadata.e2e) on the
//      non-production project; an existing account must carry the marker
//   2. admin.generateLink({ type: "magiclink" }) -> properties.hashed_token
//   3. createServerClient(...) with an in-memory cookie jar, auth.verifyOtp({ token_hash, type })
//   4. the jar's cookies go into the browser context for the app's host
//
// No test route, flag or password exists in the app, and no mail is sent.
import { createClient } from "@supabase/supabase-js";
import { createServerClient } from "@supabase/ssr";
import { env } from "./env";

export type MintedSession = {
  accessToken: string;
  cookies: { name: string; value: string }[];
};

function admin() {
  return createClient(env.supabaseUrl, env.secretKey, {
    auth: { autoRefreshToken: false, persistSession: false },
  });
}

export async function ensureUser(email: string) {
  const { error } = await admin().auth.admin.createUser({ email, email_confirm: true, app_metadata: { e2e: true } });
  if (!error) return;
  if (error.code !== "email_exists" && !/already (been )?registered|already exists/i.test(error.message)) {
    throw new Error(`e2e: createUser failed for ${email}: ${error.message}`);
  }
  // Reused across runs, but only when it is an e2e account: without the
  // marker it is a real account and the gate never touches it. A read-only
  // lookup (paged), so a real account's sign-in links stay as they are.
  for (let page = 1; ; page++) {
    const { data, error: lErr } = await admin().auth.admin.listUsers({ page, perPage: 1000 });
    if (lErr) throw new Error(`e2e: listUsers failed: ${lErr.message}`);
    const user = data.users.find((u) => u.email?.toLowerCase() === email.toLowerCase());
    if (user) {
      if (user.app_metadata?.e2e !== true) {
        throw new Error(`e2e: ${email} exists without app_metadata.e2e; refusing to sign in as a real account (local stack: npm run e2e:reset)`);
      }
      return;
    }
    if (data.users.length < 1000) throw new Error(`e2e: ${email} exists but was not found by listUsers`);
  }
}

export async function mintSession(email: string): Promise<MintedSession> {
  const { data, error } = await admin().auth.admin.generateLink({ type: "magiclink", email });
  if (error || !data.properties?.hashed_token) {
    throw new Error(`e2e: generateLink failed for ${email}: ${error?.message ?? "no hashed_token"}`);
  }
  if (data.user?.app_metadata?.e2e !== true) throw new Error(`e2e: ${email} is not an e2e account`);

  const jar = new Map<string, string>();
  const ssr = createServerClient(env.supabaseUrl, env.publishableKey, {
    cookies: {
      getAll: () => [...jar].map(([name, value]) => ({ name, value })),
      setAll: (list) => {
        for (const { name, value } of list) {
          if (value) jar.set(name, value);
          else jar.delete(name);
        }
      },
    },
  });
  const { data: v, error: vErr } = await ssr.auth.verifyOtp({
    token_hash: data.properties.hashed_token,
    type: "magiclink",
  });
  if (vErr || !v.session) throw new Error(`e2e: verifyOtp failed for ${email}: ${vErr?.message ?? "no session"}`);

  return {
    accessToken: v.session.access_token,
    cookies: [...jar].map(([name, value]) => ({ name, value })),
  };
}
