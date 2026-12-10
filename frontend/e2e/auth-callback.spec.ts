// #281: a failed OAuth callback sends a fixed code to /login, never the
// provider's or Supabase's text (invariant 5), and /login shows a fixed sentence.
import { expect } from "@playwright/test";
import { test } from "./fixtures";

test.describe("signed out", () => {
  test.use({ storageState: { cookies: [], origins: [] } });

  const cases = [
    {
      row: "E1 · provider refusal",
      path: "/auth/callback?error=access_denied&error_description=Provider%20secret%20is%20stale",
      location: "/login?error=provider",
      leak: "Provider secret",
    },
    {
      row: "E2 · code exchange fails",
      path: "/auth/callback?code=not-a-real-code",
      location: "/login?error=exchange_failed",
      leak: "verifier",
    },
    {
      // #306: the page the sign-in started from survives a failed attempt.
      row: "E3 · code exchange fails on a deep link",
      path: "/auth/callback?code=not-a-real-code&next=%2Fsettings%3Fsince%3D7d",
      location: "/login?error=exchange_failed&next=%2Fsettings%3Fsince%3D7d",
      leak: "verifier",
    },
  ];

  for (const c of cases) {
    test(`${c.row}: the callback redirects with a fixed code`, async ({ page }) => {
      const res = await page.request.get(c.path, { maxRedirects: 0 });
      expect(res.status()).toBe(303);
      expect(res.headers()["location"]).toBe(c.location);

      await page.goto(c.location);
      await expect(page.getByText("Sign-in failed. Please try again.").first()).toBeVisible();
      await expect(page.locator("body")).not.toContainText(c.leak);
    });
  }
});
