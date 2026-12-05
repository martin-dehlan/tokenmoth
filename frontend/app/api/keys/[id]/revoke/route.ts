import { NextResponse } from "next/server";
import { verifiedAccessToken } from "@/lib/auth";
import { env } from "@/lib/env";

const API = env.apiUrl;

export async function POST(_req: Request, props: { params: Promise<{ id: string }> }) {
  const params = await props.params;
  const token = (await verifiedAccessToken()) ?? "";
  const r = await fetch(`${API}/v1/keys/${encodeURIComponent(params.id)}/revoke`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}` },
  });
  return new NextResponse(r.ok ? null : await r.text(), { status: r.status });
}
