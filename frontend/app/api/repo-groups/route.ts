import { NextRequest } from "next/server";
import { API, relay, token } from "./relay";

// Proxy → /v1/repo-groups with the signed-in user's JWT (kept server-side).
// GET lists the user's repo groups + members; POST merges repos into a group
// (#224). DELETE lives in [group]/route.ts.
export async function GET() {
  const r = await fetch(`${API}/v1/repo-groups`, {
    headers: { Authorization: `Bearer ${await token()}` },
    cache: "no-store",
  });
  return relay(r);
}

export async function POST(req: NextRequest) {
  const r = await fetch(`${API}/v1/repo-groups`, {
    method: "POST",
    headers: { Authorization: `Bearer ${await token()}`, "content-type": "application/json" },
    body: await req.text(),
    cache: "no-store",
  });
  return relay(r);
}
