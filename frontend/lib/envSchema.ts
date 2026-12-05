// The app's public env, parsed once (next-feature-stack, Env). Pure so
// `node --test` loads it (lib/envSchema.test.mjs); lib/env.public.ts feeds it
// the values. The server part is lib/serverEnvSchema.ts. A missing or malformed value throws, and since the pages and
// route handlers import these modules, `next build` fails, not a user's request.
// The message names variables only, never a value.
import { z } from "zod";

// An empty value (`NAME=` in .env.example) counts as unset.
const optional = <T extends z.ZodType>(t: T) =>
  z.preprocess((v) => (v === "" ? undefined : v), t.optional());

const publicSchema = z.object({
  NEXT_PUBLIC_SUPABASE_URL: z.url(),
  NEXT_PUBLIC_SUPABASE_ANON_KEY: z.string().min(1),
  // The API as the user's CLI reaches it (shown in the setup command).
  NEXT_PUBLIC_TOKENMOTH_API_URL: z.url(),
  NEXT_PUBLIC_POSTHOG_KEY: optional(z.string()),
  NEXT_PUBLIC_POSTHOG_HOST: optional(z.url()),
  NEXT_PUBLIC_DEMO_MOTION: optional(z.enum(["full"])),
});

export type PublicEnv = {
  supabaseUrl: string;
  supabaseAnonKey: string;
  apiUrl: string;
  posthogKey: string | undefined;
  posthogHost: string;
  demoMotion: "full" | undefined;
};

function fail(kind: string, error: z.ZodError): never {
  const names = error.issues.map((i) => `${i.path.join(".")} (${i.code})`).join(", ");
  throw new Error(`env: invalid or missing ${kind} values: ${names}. See frontend/.env.example.`);
}

export function parsePublicEnv(raw: Record<string, string | undefined>): PublicEnv {
  const r = publicSchema.safeParse(raw);
  if (!r.success) fail("public", r.error);
  const e = r.data;
  return {
    supabaseUrl: e.NEXT_PUBLIC_SUPABASE_URL,
    supabaseAnonKey: e.NEXT_PUBLIC_SUPABASE_ANON_KEY,
    apiUrl: e.NEXT_PUBLIC_TOKENMOTH_API_URL,
    posthogKey: e.NEXT_PUBLIC_POSTHOG_KEY,
    posthogHost: e.NEXT_PUBLIC_POSTHOG_HOST ?? "https://eu.i.posthog.com",
    demoMotion: e.NEXT_PUBLIC_DEMO_MOTION,
  };
}
