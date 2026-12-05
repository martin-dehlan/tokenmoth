import { NextRequest, NextResponse } from "next/server";
import { createClient } from "@/lib/supabase/server";
import { env } from "@/lib/env";

// Client-pollable proxy → /v1/repos with the signed-in user's JWT.
const API = env.apiUrl;

export async function GET(req: NextRequest) {
  const supabase = await createClient();
  const {
    data: { session },
  } = await supabase.auth.getSession();
  const since = req.nextUrl.searchParams.get("since") ?? "all";
  const r = await fetch(`${API}/v1/repos?since=${encodeURIComponent(since)}`, {
    headers: { Authorization: `Bearer ${session?.access_token ?? ""}` },
    cache: "no-store",
  });
  return new NextResponse(await r.text(), {
    status: r.status,
    headers: { "content-type": "application/json" },
  });
}
