import { NextResponse } from "next/server";
import { createClient } from "@/lib/supabase/server";

// DELETE /api/account → proxies to backend DELETE /v1/me with the user's JWT,
// then signs the user out. Erases all account data (DSGVO Art. 17, #116).
const API = process.env.TOKENMOTH_API_URL ?? process.env.NEXT_PUBLIC_TOKENMOTH_API_URL ?? "http://localhost:8080";

export async function DELETE() {
  const supabase = await createClient();
  const {
    data: { session },
  } = await supabase.auth.getSession();

  if (!session) {
    return NextResponse.json({ error: "not authenticated" }, { status: 401 });
  }

  let r: Response;
  try {
    r = await fetch(`${API}/v1/me`, {
      method: "DELETE",
      headers: { Authorization: `Bearer ${session.access_token}` },
      cache: "no-store",
    });
  } catch (e) {
    console.error("[api/account] delete failed: API unreachable", e);
    return NextResponse.json({ error: "delete_failed" }, { status: 502 });
  }

  if (!r.ok && r.status !== 204) {
    // The API's text stays in the log; the client gets a fixed code (invariant 5).
    const detail = await r.text().catch(() => "");
    console.error(`[api/account] delete failed: API responded ${r.status}`, detail.slice(0, 500));
    // An expired JWT is a 401 here too, so the client asks to sign in again.
    return NextResponse.json({ error: "delete_failed" }, { status: r.status === 401 ? 401 : 502 });
  }

  // Clear the local session so the user is logged out after deletion.
  await supabase.auth.signOut();
  return new NextResponse(null, { status: 204 });
}
