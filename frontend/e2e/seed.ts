// What each e2e account holds after the setup. Input tokens only, so a repo's
// total is sessions × tokensPerSession.
export const SEED = {
  a: [
    { repo: "e2e-alpha", sessions: 2, tokensPerSession: 1500 }, // 3.0K
    { repo: "e2e-beta", sessions: 1, tokensPerSession: 1200 }, // 1.2K
    { repo: "e2e-gamma", sessions: 1, tokensPerSession: 700 }, // 700
  ],
  b: [{ repo: "e2e-bravo", sessions: 1, tokensPerSession: 900 }],
};

export const total = (repo: string) => {
  const s = [...SEED.a, ...SEED.b].find((r) => r.repo === repo)!;
  return s.sessions * s.tokensPerSession;
};

/** Same format as fmtTokens in lib/format.ts. */
export function fmt(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}K`;
  return `${n}`;
}
