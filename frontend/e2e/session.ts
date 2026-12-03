// Sign-in for e2e accounts without the OAuth screen.
//
// The app signs in only with Google/GitHub and keeps the session in
// @supabase/ssr cookies. The setup mints a real session for an e2e account and
// lets @supabase/ssr itself write the cookies, so their name, chunking and
// encoding are exactly what the app's middleware and server client read:
//
//   1. admin.createUser (email confirmed, no password) on the non-production project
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
  return createClient(env.supabaseUrl, env.serviceRoleKey, {
    auth: { autoRefreshToken: false, persistSession: false },
  });
}

export async function ensureUser(email: string) {
  const { error } = await admin().auth.admin.createUser({ email, email_confirm: true });
  // An existing account is fine: the e2e accounts are reused across runs.
  if (error && !/already (been )?registered|already exists/i.test(error.message)) {
    throw new Error(`e2e: createUser failed for ${email}: ${error.message}`);
  }
}

export async function mintSession(email: string): Promise<MintedSession> {
  const { data, error } = await admin().auth.admin.generateLink({ type: "magiclink", email });
  if (error || !data.properties?.hashed_token) {
    throw new Error(`e2e: generateLink failed for ${email}: ${error?.message ?? "no hashed_token"}`);
  }

  const jar = new Map<string, string>();
  const ssr = createServerClient(env.supabaseUrl, env.anonKey, {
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
