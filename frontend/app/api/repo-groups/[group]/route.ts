import { NextRequest } from "next/server";
import { API, relay, token } from "../relay";

// Proxy → DELETE /v1/repo-groups/:group with the signed-in user's JWT. Unmerges
// a group (members split back to raw names); `?member=<repo>` pulls one repo out
// of the group instead (#224).
export async function DELETE(req: NextRequest, props: { params: Promise<{ group: string }> }) {
  const params = await props.params;
  const member = req.nextUrl.searchParams.get("member");
  const qs = member ? `?member=${encodeURIComponent(member)}` : "";
  const r = await fetch(
    `${API}/v1/repo-groups/${encodeURIComponent(params.group)}${qs}`,
    {
      method: "DELETE",
      headers: { Authorization: `Bearer ${await token()}` },
      cache: "no-store",
    },
  );
  return relay(r);
}
