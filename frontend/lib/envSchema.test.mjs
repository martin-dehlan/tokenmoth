// Run with `npm test` (Node 22.18+ / 24 loads the .ts module natively).
import { test } from "node:test";
import assert from "node:assert/strict";
import { parsePublicEnv } from "./envSchema.ts";
import { parseServerEnv } from "./serverEnvSchema.ts";

const full = {
  NEXT_PUBLIC_SUPABASE_URL: "https://abc.supabase.co",
  NEXT_PUBLIC_SUPABASE_ANON_KEY: "sb_publishable_test",
  NEXT_PUBLIC_TOKENMOTH_API_URL: "https://api.example.test",
  NEXT_PUBLIC_POSTHOG_KEY: "",
  NEXT_PUBLIC_POSTHOG_HOST: "",
  NEXT_PUBLIC_DEMO_MOTION: "",
};

test("a complete env parses; empty optional values count as unset", () => {
  const e = parsePublicEnv(full);
  assert.equal(e.supabaseUrl, "https://abc.supabase.co");
  assert.equal(e.apiUrl, "https://api.example.test");
  assert.equal(e.posthogKey, undefined);
  assert.equal(e.posthogHost, "https://eu.i.posthog.com");
  assert.equal(e.demoMotion, undefined);
});

test("a missing required value throws with its name and no value", () => {
  assert.throws(
    () => parsePublicEnv({ ...full, NEXT_PUBLIC_SUPABASE_ANON_KEY: undefined }),
    (e) => /NEXT_PUBLIC_SUPABASE_ANON_KEY/.test(e.message) && !e.message.includes("abc.supabase.co"),
  );
});

test("a malformed URL throws and names the variable, not the value", () => {
  assert.throws(
    () => parsePublicEnv({ ...full, NEXT_PUBLIC_TOKENMOTH_API_URL: "localhost-without-scheme" }),
    (e) => /NEXT_PUBLIC_TOKENMOTH_API_URL/.test(e.message) && !e.message.includes("localhost-without-scheme"),
  );
});

test("only http(s) URLs pass, for the public and the server schema", () => {
  const pub = parsePublicEnv(full);
  for (const v of ["localhost:8080", "javascript:alert(1)", "ftp://files.example.test", "https://"]) {
    assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_TOKENMOTH_API_URL: v }), /NEXT_PUBLIC_TOKENMOTH_API_URL/, v);
    assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_SUPABASE_URL: v }), /NEXT_PUBLIC_SUPABASE_URL/, v);
    assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_POSTHOG_HOST: v }), /NEXT_PUBLIC_POSTHOG_HOST/, v);
    assert.throws(() => parseServerEnv({ TOKENMOTH_API_URL: v }, pub), /TOKENMOTH_API_URL/, v);
  }
  assert.equal(parsePublicEnv({ ...full, NEXT_PUBLIC_TOKENMOTH_API_URL: "http://localhost:8080" }).apiUrl, "http://localhost:8080");
});

test("surrounding whitespace is rejected, by name", () => {
  assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_TOKENMOTH_API_URL: "https://api.example.test\n" }), /NEXT_PUBLIC_TOKENMOTH_API_URL \(surrounding whitespace\)/);
  assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_SUPABASE_ANON_KEY: "   " }), /NEXT_PUBLIC_SUPABASE_ANON_KEY/);
  assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_POSTHOG_KEY: " phc_x" }), /NEXT_PUBLIC_POSTHOG_KEY/);
});

test("every bad name is listed at once", () => {
  assert.throws(
    () => parsePublicEnv({ NEXT_PUBLIC_DEMO_MOTION: "loud" }),
    (e) => ["NEXT_PUBLIC_SUPABASE_URL", "NEXT_PUBLIC_SUPABASE_ANON_KEY", "NEXT_PUBLIC_TOKENMOTH_API_URL", "NEXT_PUBLIC_DEMO_MOTION"].every((n) => e.message.includes(n)),
  );
});

test("demo motion accepts only 'full'", () => {
  assert.equal(parsePublicEnv({ ...full, NEXT_PUBLIC_DEMO_MOTION: "full" }).demoMotion, "full");
  assert.throws(() => parsePublicEnv({ ...full, NEXT_PUBLIC_DEMO_MOTION: "loud" }), /NEXT_PUBLIC_DEMO_MOTION/);
});

test("the server API URL falls back to the public one", () => {
  const pub = parsePublicEnv(full);
  assert.equal(parseServerEnv({}, pub).apiUrl, "https://api.example.test");
  assert.equal(parseServerEnv({ TOKENMOTH_API_URL: "" }, pub).apiUrl, "https://api.example.test");
  assert.equal(parseServerEnv({ TOKENMOTH_API_URL: "http://10.0.0.5:8080" }, pub).apiUrl, "http://10.0.0.5:8080");
  assert.throws(() => parseServerEnv({ TOKENMOTH_API_URL: "nope" }, pub), /TOKENMOTH_API_URL/);
});
