import { NextResponse } from "next/server";
import { verifiedAccessToken } from "@/lib/auth";
import { isBodilessStatus } from "@/lib/repoGroups";
import { env } from "@/lib/env";

// Shared by the /api/repo-groups proxy routes (#224).
export const API =
  env.apiUrl;

export async function token() {
  return (await verifiedAccessToken()) ?? "";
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
