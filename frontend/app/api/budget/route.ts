import { NextRequest, NextResponse } from "next/server";
import { verifiedAccessToken } from "@/lib/auth";
import { env } from "@/lib/env";

// Proxy → /v1/budget with the signed-in user's JWT. GET returns the monthly
// budget + month-to-date spend; PUT updates the budget (#30).
const API = env.apiUrl;

async function token() {
  return (await verifiedAccessToken()) ?? "";
}

export async function GET() {
  const r = await fetch(`${API}/v1/budget`, {
    headers: { Authorization: `Bearer ${await token()}` },
    cache: "no-store",
  });
  return new NextResponse(await r.text(), {
    status: r.status,
    headers: { "content-type": "application/json" },
  });
}

export async function PUT(req: NextRequest) {
  const r = await fetch(`${API}/v1/budget`, {
    method: "PUT",
    headers: {
      Authorization: `Bearer ${await token()}`,
      "content-type": "application/json",
    },
    body: await req.text(),
    cache: "no-store",
  });
  return new NextResponse(await r.text(), {
    status: r.status,
    headers: { "content-type": "application/json" },
  });
}
