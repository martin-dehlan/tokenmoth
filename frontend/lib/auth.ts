// The one server-side auth check before a request goes to the Rust API
// (next-feature-stack, Auth checks). getSession() alone only reads the cookie;
// getUser() asks Supabase Auth whether its access token is valid. The token is
// handed out only after that check passed. The Rust API still verifies the JWT
// itself, so this is defence in depth.
import "server-only";
import { createClient } from "./supabase/server";

// The signed-in user's access token, or null when there is no session or
// Supabase Auth rejects it (expired beyond refresh, revoked, signed out elsewhere).
export async function verifiedAccessToken(): Promise<string | null> {
  const supabase = await createClient();
  const {
    data: { user },
    error,
  } = await supabase.auth.getUser();
  if (error || !user) return null;
  // Same client, so this is the session getUser() just verified (refreshed if it
  // had expired). Only its token is used, never its unverified user object.
  const {
    data: { session },
  } = await supabase.auth.getSession();
  return session?.access_token ?? null;
}
