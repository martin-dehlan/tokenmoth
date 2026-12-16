"use client";

import posthog from "posthog-js";
import { PostHogProvider as PHProvider } from "posthog-js/react";
import { usePathname, useSearchParams } from "next/navigation";
import { Suspense, useEffect, useState } from "react";
import { scrubRepoNames } from "@/lib/analyticsScrub";
import { CONSENT_EVENT, readConsent } from "@/lib/consent";
import { publicEnv } from "@/lib/env.public";

const KEY = publicEnv.posthogKey;
const HOST = publicEnv.posthogHost;

let initialized = false;

// Init PostHog lazily, only after the user has granted analytics consent
// (§25 TDDDG). Starts opted-out so nothing is captured before that.
function ensureInitialized() {
  if (initialized || typeof window === "undefined" || !KEY) return;
  posthog.init(KEY, {
    api_host: HOST,
    capture_pageview: false, // we send $pageview on route change below
    person_profiles: "identified_only",
    opt_out_capturing_by_default: true,
    // Repo names stay out of analytics. `before_send` rewrites page addresses in
    // every event. The automatic captures below read link texts, labels, pixels or
    // error messages, or (flags) skip `before_send`, so they are off here, whatever
    // the PostHog project settings say. The app sends its own named events.
    before_send: scrubRepoNames,
    autocapture: false,
    rageclick: false,
    capture_dead_clicks: false,
    capture_heatmaps: false,
    capture_exceptions: false,
    capture_performance: false,
    disable_session_recording: true,
    disable_surveys: true,
    advanced_disable_flags: true,
  });
  initialized = true;
}

function PageviewTracker({ enabled }: { enabled: boolean }) {
  const pathname = usePathname();
  const search = useSearchParams();
  useEffect(() => {
    // `enabled` flips to true right after consent is granted (and posthog is
    // initialized), so the page the user consented on is captured too.
    if (enabled && KEY && readConsent() === "granted") {
      posthog.capture("$pageview", { $current_url: window.location.href });
    }
  }, [enabled, pathname, search]);
  return null;
}

// No-ops cleanly when NEXT_PUBLIC_POSTHOG_KEY is unset.
//
// The tree is intentionally STABLE: we always wrap children in PHProvider so
// granting/withdrawing consent never changes the element type (which would
// unmount and remount the entire app, losing client state mid-flow, e.g.
// onboarding). GDPR gating is unchanged: posthog stays uninitialized and
// opted-out — no network calls — until consent is granted.
export default function PostHogProvider({ children }: { children: React.ReactNode }) {
  const [granted, setGranted] = useState(false);

  useEffect(() => {
    if (!KEY) return;

    const apply = () => {
      const consent = readConsent();
      if (consent === "granted") {
        ensureInitialized();
        posthog.opt_in_capturing();
        setGranted(true);
      } else {
        // Withdrawn or denied — stop capturing.
        if (initialized) posthog.opt_out_capturing();
        setGranted(false);
      }
    };

    apply();
    window.addEventListener(CONSENT_EVENT, apply);
    return () => window.removeEventListener(CONSENT_EVENT, apply);
  }, []);

  return (
    <PHProvider client={posthog}>
      {KEY && (
        <Suspense fallback={null}>
          <PageviewTracker enabled={granted} />
        </Suspense>
      )}
      {children}
    </PHProvider>
  );
}
