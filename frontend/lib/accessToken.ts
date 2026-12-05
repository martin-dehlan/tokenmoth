// The check behind lib/auth.ts verifiedAccessToken(), pure so `node --test`
// loads it (lib/accessToken.test.mjs) without the server-only import.
// getSession() alone only parses the cookie; getUser() asks Supabase Auth
// whether its access token is valid. The token is handed out only after that
// check passed (#284).
type AuthClient = {
  auth: {
    getUser(): Promise<{ data: { user: unknown }; error: unknown }>;
    getSession(): Promise<{ data: { session: { access_token: string } | null } }>;
  };
};

export async function accessTokenOf(client: AuthClient): Promise<string | null> {
  const {
    data: { user },
    error,
  } = await client.auth.getUser();
  if (error || !user) return null;
  // Same client, so this is the session getUser() just verified (refreshed if it
  // had expired). Only its token is used, never its unverified user object.
  const {
    data: { session },
  } = await client.auth.getSession();
  return session?.access_token ?? null;
}
