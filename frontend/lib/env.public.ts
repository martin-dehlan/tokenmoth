// Client-safe env. Next inlines only literal `process.env.NEXT_PUBLIC_*` reads
// into the browser bundle, so each value is read by name here, never through
// `process.env` as an object. Every NEXT_PUBLIC_ read of the app goes through it.
import { parsePublicEnv } from "./envSchema";

export const publicEnv = parsePublicEnv({
  NEXT_PUBLIC_SUPABASE_URL: process.env.NEXT_PUBLIC_SUPABASE_URL,
  NEXT_PUBLIC_SUPABASE_ANON_KEY: process.env.NEXT_PUBLIC_SUPABASE_ANON_KEY,
  NEXT_PUBLIC_TOKENMOTH_API_URL: process.env.NEXT_PUBLIC_TOKENMOTH_API_URL,
  NEXT_PUBLIC_POSTHOG_KEY: process.env.NEXT_PUBLIC_POSTHOG_KEY,
  NEXT_PUBLIC_POSTHOG_HOST: process.env.NEXT_PUBLIC_POSTHOG_HOST,
  NEXT_PUBLIC_DEMO_MOTION: process.env.NEXT_PUBLIC_DEMO_MOTION,
});
