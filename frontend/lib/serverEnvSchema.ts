// The server part of the env schema, kept apart from lib/envSchema.ts so the
// browser bundle carries no server env names. Pure, and only a type import
// from a local file, so `node --test` loads it (lib/envSchema.test.mjs);
// lib/env.ts feeds it the values.
import { z } from "zod";
import type { PublicEnv } from "./envSchema";

const serverSchema = z.object({
  // The API as the server reaches it; falls back to the public URL. An empty
  // value counts as unset; http(s) only (plain z.url() accepts `localhost:8080`).
  TOKENMOTH_API_URL: z.preprocess((v) => (v === "" ? undefined : v), z.url({ protocol: /^https?$/ }).optional()),
});

export type ServerEnv = { apiUrl: string };

export function parseServerEnv(raw: Record<string, string | undefined>, pub: PublicEnv): ServerEnv {
  const r = serverSchema.safeParse(raw);
  if (!r.success) {
    // Names only, never a value (same message shape as lib/envSchema.ts).
    const names = r.error.issues.map((i) => `${i.path.join(".")} (${i.code})`).join(", ");
    throw new Error(`env: invalid or missing server values: ${names}. See frontend/.env.example.`);
  }
  return { apiUrl: r.data.TOKENMOTH_API_URL ?? pub.apiUrl };
}
