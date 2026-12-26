import { NextRequest, NextResponse } from "next/server";
import { verifiedAccessToken } from "@/lib/auth";
import { env } from "@/lib/env";

// Proxy → /v1/export with the user's JWT; passes through the download headers.
// The body is streamed: Vercel refuses a buffered response over 4.5 MB, and a
// JSON export with the usage per turn can be larger.
const API = env.apiUrl;

export async function GET(req: NextRequest) {
  const token = (await verifiedAccessToken()) ?? "";
  const qs = req.nextUrl.searchParams.toString();
  const r = await fetch(`${API}/v1/export?${qs}`, {
    headers: { Authorization: `Bearer ${token}` },
    cache: "no-store",
  });
  const headers = new Headers();
  headers.set("content-type", r.headers.get("content-type") ?? "application/octet-stream");
  const cd = r.headers.get("content-disposition");
  if (cd) headers.set("content-disposition", cd);
  return new NextResponse(r.body, { status: r.status, headers });
}
