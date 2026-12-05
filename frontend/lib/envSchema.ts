// The app's public env, parsed once (next-feature-stack, Env). Plain checks,
// not zod: lib/env.public.ts runs in the browser too, and zod there would add
// ~30 KB gzip to every page to re-check values the build already checked.
// Pure so `node --test` loads it (lib/envSchema.test.mjs). The server part is
// lib/serverEnvSchema.ts (zod, server only).
// A missing or malformed value throws, and since the pages and route handlers
// import these modules, `next build` fails, not a user's request. The message
// names variables only, never a value.

export type PublicEnv = {
  supabaseUrl: string;
  supabaseAnonKey: string;
  apiUrl: string;
  posthogKey: string | undefined;
  posthogHost: string;
  demoMotion: "full" | undefined;
};

type Raw = Record<string, string | undefined>;

// http(s) only: `new URL("localhost:8080")` parses with the protocol
// "localhost:", and `javascript:` or `ftp:` URLs parse too.
export function isHttpUrl(v: string): boolean {
  try {
    const u = new URL(v);
    return (u.protocol === "http:" || u.protocol === "https:") && u.hostname !== "";
  } catch {
    return false;
  }
}

export function parsePublicEnv(raw: Raw): PublicEnv {
  const bad: string[] = [];
  // An empty value (`NAME=` in .env.example) counts as unset. Surrounding
  // whitespace (a newline from `echo … | vercel env add`) is an error: it would
  // end up in the setup command the dashboard shows.
  const get = (name: string) => {
    const v = raw[name];
    if (v === undefined || v === "") return undefined;
    if (v !== v.trim()) bad.push(`${name} (surrounding whitespace)`);
    return v;
  };
  const url = (name: string, required: boolean) => {
    const v = get(name);
    if (v === undefined) {
      if (required) bad.push(`${name} (missing)`);
    } else if (!isHttpUrl(v)) bad.push(`${name} (not an http(s) URL)`);
    return v;
  };

  const supabaseUrl = url("NEXT_PUBLIC_SUPABASE_URL", true);
  const supabaseAnonKey = get("NEXT_PUBLIC_SUPABASE_ANON_KEY");
  if (supabaseAnonKey === undefined) bad.push("NEXT_PUBLIC_SUPABASE_ANON_KEY (missing)");
  // The API as the user's CLI reaches it (shown in the setup command).
  const apiUrl = url("NEXT_PUBLIC_TOKENMOTH_API_URL", true);
  const posthogKey = get("NEXT_PUBLIC_POSTHOG_KEY");
  const posthogHost = url("NEXT_PUBLIC_POSTHOG_HOST", false);
  const demoMotion = get("NEXT_PUBLIC_DEMO_MOTION");
  if (demoMotion !== undefined && demoMotion !== "full") bad.push("NEXT_PUBLIC_DEMO_MOTION (only 'full')");

  if (bad.length > 0) {
    throw new Error(`env: invalid or missing public values: ${bad.join(", ")}. See frontend/.env.example.`);
  }
  return {
    supabaseUrl: supabaseUrl!,
    supabaseAnonKey: supabaseAnonKey!,
    apiUrl: apiUrl!,
    posthogKey,
    posthogHost: posthogHost ?? "https://eu.i.posthog.com",
    demoMotion: demoMotion as "full" | undefined,
  };
}
