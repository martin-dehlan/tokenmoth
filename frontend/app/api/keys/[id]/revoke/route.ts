import { NextResponse } from "next/server";
import { createClient } from "@/lib/supabase/server";
import { env } from "@/lib/env";

const API = env.apiUrl;

export async function POST(_req: Request, props: { params: Promise<{ id: string }> }) {
  const params = await props.params;
  const supabase = await createClient();
  const {
    data: { session },
  } = await supabase.auth.getSession();
  const r = await fetch(`${API}/v1/keys/${encodeURIComponent(params.id)}/revoke`, {
    method: "POST",
    headers: { Authorization: `Bearer ${session?.access_token ?? ""}` },
  });
  return new NextResponse(r.ok ? null : await r.text(), { status: r.status });
}
