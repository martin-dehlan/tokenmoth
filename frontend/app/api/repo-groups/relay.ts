import { NextResponse } from "next/server";
import { createClient } from "@/lib/supabase/server";

// Shared by the /api/repo-groups proxy routes (#224).
export const API =
  process.env.TOKENMOTH_API_URL ?? process.env.NEXT_PUBLIC_TOKENMOTH_API_URL ?? "http://localhost:8080";

export async function token() {
  const supabase = createClient();
  const {
    data: { session },
  } = await supabase.auth.getSession();
  return session?.access_token ?? "";
}

// Pass the API's answer through. A 204 (merge / unmerge succeeded) must stay
// bodiless: `new NextResponse("", { status: 204 })` throws, which turned every
// successful dashboard merge into a 500.
export async function relay(r: Response) {
  if (r.status === 204) return new NextResponse(null, { status: 204 });
  return new NextResponse(await r.text(), {
    status: r.status,
    headers: { "content-type": "application/json" },
  });
}
