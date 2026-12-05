import { NextResponse } from "next/server";
import { createClient } from "@/lib/supabase/server";
import { isBodilessStatus } from "@/lib/repoGroups";
import { env } from "@/lib/env";

// Shared by the /api/repo-groups proxy routes (#224).
export const API =
  env.apiUrl;

export async function token() {
  const supabase = await createClient();
  const {
    data: { session },
  } = await supabase.auth.getSession();
  return session?.access_token ?? "";
}

// Pass the API's answer through. A 204 (merge / unmerge succeeded) must stay
// bodiless: `new NextResponse("", { status: 204 })` throws, which turned every
// successful dashboard merge into a 500.
export async function relay(r: Response) {
  if (isBodilessStatus(r.status)) return new NextResponse(null, { status: r.status });
  return new NextResponse(await r.text(), {
    status: r.status,
    headers: { "content-type": "application/json" },
  });
}
