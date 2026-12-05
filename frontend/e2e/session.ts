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

// One real sign-in through the app's own callback (#298): the PKCE flow the
// login page starts, with an email link standing in for the OAuth screen.
//
//   1. @supabase/ssr signInWithOtp({ emailRedirectTo }) with an in-memory jar:
//      the same library and storage key as the login page's browser client, so
//      the jar holds the code verifier cookie the callback needs
//   2. the local stack's Mailpit catches the mail; the spec opens its link,
//      Supabase verifies it and redirects to emailRedirectTo with ?code=
//   3. /auth/callback exchanges the code and sets the session cookies
//
// The local stack only: the mail must reach the loopback Mailpit on the e2e
// allow list (env.ts). A hosted project would send real mail and never fill it.
const LOOPBACK_HOSTS = new Set(["127.0.0.1", "localhost", "[::1]", "::1"]);
const mailSince = new Map<string, number>();

export async function startEmailSignIn(email: string, redirectTo: string) {
  if (!LOOPBACK_HOSTS.has(new URL(env.supabaseUrl).hostname)) {
    throw new Error("e2e: email sign-in runs on the local stack only (its mail goes to the local Mailpit)");
  }
  const del = await fetch(`${env.mailpitUrl}/api/v1/search?query=${encodeURIComponent(`to:"${email}"`)}`, {
    method: "DELETE",
  });
  if (!del.ok) throw new Error(`e2e: Mailpit did not clear old mail (${del.status}); is it on ${env.mailpitUrl}?`);
  mailSince.set(email, Date.now() - 1000);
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
  const { error } = await ssr.auth.signInWithOtp({
    email,
    options: { emailRedirectTo: redirectTo, shouldCreateUser: false },
  });
  if (error) throw new Error(`e2e: signInWithOtp failed for ${email}: ${error.message}`);
  // supabase-js keeps the verifier under several names (one per flow plus the
  // classic key); the callback reads whichever it needs, so all of them go.
  const verifier = [...jar].filter(([name]) => name.endsWith("-code-verifier"));
  if (verifier.length === 0) throw new Error("e2e: no code verifier cookie after signInWithOtp");
  return verifier.map(([name, value]) => ({ name, value }));
}

/** The sign-in link of the mail to `email` sent after startEmailSignIn, from the local Mailpit. */
export async function emailLink(email: string): Promise<string> {
  const q = encodeURIComponent(`to:"${email}"`);
  const since = mailSince.get(email) ?? 0;
  for (let i = 0; i < 50; i++) {
    const list = (await (await fetch(`${env.mailpitUrl}/api/v1/search?query=${q}&limit=1`)).json()) as {
      messages?: { ID: string; Created: string }[];
    };
    const m = list.messages?.[0];
    const id = m && Date.parse(m.Created) >= since ? m.ID : undefined;
    if (id) {
      const msg = (await (await fetch(`${env.mailpitUrl}/api/v1/message/${id}`)).json()) as { HTML?: string };
      const href = msg.HTML?.match(/href="([^"]*\/auth\/v1\/verify[^"]*)"/)?.[1];
      if (!href) throw new Error("e2e: the sign-in mail has no verify link");
      return href.replace(/&amp;/g, "&");
    }
    await new Promise((r) => setTimeout(r, 200));
  }
  throw new Error(`e2e: no sign-in mail for ${email} in Mailpit`);
}
