// The one server-side auth check before a request goes to the Rust API
// (next-feature-stack, Auth checks). The Rust API still verifies the JWT
// itself; this also catches a session revoked on the server, which the JWT
// alone does not show. The logic is lib/accessToken.ts (unit-tested).
import "server-only";
import { createClient } from "./supabase/server";
import { accessTokenOf } from "./accessToken";

// The signed-in user's access token, or null when there is no session or
// Supabase Auth rejects it (expired beyond refresh, revoked, signed out elsewhere).
export async function verifiedAccessToken(): Promise<string | null> {
  return accessTokenOf(await createClient());
}
