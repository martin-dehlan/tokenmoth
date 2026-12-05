import { createBrowserClient } from "@supabase/ssr";
import { publicEnv } from "@/lib/env.public";

// Each sign-in tags its callback URL with its flow id (`sb_flow_id`), so
// /auth/callback exchanges the code with that flow's verifier even when another
// tab started a sign-in later (#299). Our redirect list uses `/**` patterns,
// which accept the extra query parameter.
export function createClient() {
  return createBrowserClient(
    publicEnv.supabaseUrl,
    publicEnv.supabaseAnonKey,
    { auth: { experimental: { appendPkceFlowIdToRedirects: true } } },
  );
}
