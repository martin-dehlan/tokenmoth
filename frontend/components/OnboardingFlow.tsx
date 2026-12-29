"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import Link from "next/link";
import posthog from "posthog-js";
import OsSelect from "@/components/OsSelect";
import MethodSelect from "@/components/MethodSelect";
import BackfillCommand from "@/components/BackfillCommand";
import CopyIconButton from "@/components/CopyIconButton";
import { detectOs, installSequence, methodNote, statusCommand, type Method, type Os } from "@/lib/install";
import { publicEnv } from "@/lib/env.public";
import { loginPath } from "@/lib/safeNext";

const PH = publicEnv.posthogKey;
const API_URL = publicEnv.apiUrl;

// How long to wait for the first session before showing troubleshooting + an
// escape hatch to the dashboard. Polling continues in the background regardless.
const SLOW_MS = 40_000;

const NET_ERR = "Couldn't reach the server. Check your connection and try again.";

type Phase = "init" | "have-key" | "creating" | "ready" | "received";

export default function OnboardingFlow() {
  const [key, setKey] = useState<string | null>(null);
  const [phase, setPhase] = useState<Phase>("init");
  const [copied, setCopied] = useState(false);
  const [keyCopied, setKeyCopied] = useState(false);
  const [keyCopyFailed, setKeyCopyFailed] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [sessionExpired, setSessionExpired] = useState(false);
  const [waitedLong, setWaitedLong] = useState(false);
  const [method, setMethod] = useState<Method>("npm");
  const [os, setOs] = useState<Os>("macos");

  // Guess the visitor's OS after mount (keeps SSR output stable).
  useEffect(() => {
    const guess = detectOs();
    if (guess) setOs(guess);
  }, []);

  const createKey = useCallback(async () => {
    setPhase("creating");
    setErr(null);
    setSessionExpired(false);
    try {
      const r = await fetch("/api/keys", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ label: "onboarding" }),
      });
      if (!r.ok) {
        // Distinguish an expired session (actionable: sign in) from other
        // failures (actionable: retry). Never surface a raw status/stack.
        if (r.status === 401) {
          setSessionExpired(true);
          setErr("Your session expired. Sign in to continue.");
        } else {
          setErr("Couldn't create your key. Please try again.");
        }
        setPhase("have-key");
        return;
      }
      const d = await r.json();
      setKey(d.key);
      setPhase("ready");
      if (PH) posthog.capture("onboarding_key_created");
    } catch {
      setErr(NET_ERR);
      setPhase("have-key");
    }
  }, []);

  // On arrival: always mint a fresh key and show the command immediately — no
  // gate. A key's secret can't be re-shown, so even users with an existing key
  // need a new one to copy; minting it for them removes a pointless click. The
  // ref guards against React's double-invoke (and any remount) so one visit
  // creates exactly one key. Failures (incl. 401) fall through to the "have-key"
  // retry/sign-in surface via createKey().
  const minted = useRef(false);
  useEffect(() => {
    if (minted.current) return;
    minted.current = true;
    createKey();
  }, [createKey]);

  // Once the command is shown, poll for the first session. After SLOW_MS,
  // reveal troubleshooting + a dashboard escape hatch (polling keeps running).
  useEffect(() => {
    if (phase !== "ready") return;
    setWaitedLong(false);
    const slow = setTimeout(() => setWaitedLong(true), SLOW_MS);
    const id = setInterval(async () => {
      try {
        const r = await fetch("/api/repos?since=all", { cache: "no-store" });
        if (r.ok) {
          const d = await r.json();
          if (Array.isArray(d.repos) && d.repos.length > 0) {
            setPhase("received");
            clearInterval(id);
          }
        }
      } catch {
        /* transient — keep polling */
      }
    }, 4000);
    return () => {
      clearInterval(id);
      clearTimeout(slow);
    };
  }, [phase]);

  // The key is not part of the command (#263): setup asks for it and keeps it
  // in ~/.tokenmoth/credentials, so a copied or shared command never leaks it.
  const cmd = key ? installSequence(method, os, `--api-url ${API_URL}`).join("\n") : "";
  const note = methodNote(method, os);

  async function copy() {
    try {
      await navigator.clipboard.writeText(cmd);
      setCopied(true);
      setCopyFailed(false);
      if (PH) posthog.capture("onboarding_install_copied");
      setTimeout(() => setCopied(false), 1600);
    } catch {
      // Clipboard API unavailable (insecure context / old browser) — tell the
      // user to copy by hand instead of failing silently.
      setCopyFailed(true);
    }
  }

  async function copyKey() {
    if (!key) return;
    try {
      await navigator.clipboard.writeText(key);
      setKeyCopied(true);
      setKeyCopyFailed(false);
      setTimeout(() => setKeyCopied(false), 1600);
    } catch {
      setKeyCopyFailed(true);
    }
  }

  return (
    <div className="flex flex-col gap-6">
      {/* step 1 */}
      <div>
        <div className="text-[10px] uppercase tracking-label text-muted mb-2.5">
          1 · install &amp; connect: run in your terminal
        </div>

        {phase === "creating" || phase === "init" ? (
          <div className="font-mono text-[12px] text-faint">preparing your key…</div>
        ) : phase === "have-key" ? (
          sessionExpired ? (
            <Link
              href={loginPath("/onboarding", "")}
              className="inline-flex items-center gap-2 rounded-btn bg-ink px-5 py-2.5 text-[14px] font-medium text-canvas shadow-btn transition-colors hover:opacity-90 active:translate-y-px"
            >
              Sign in to continue →
            </Link>
          ) : (
            <button
              className="inline-flex items-center gap-2 rounded-btn bg-ink px-5 py-2.5 text-[14px] font-medium text-canvas shadow-btn transition-colors hover:opacity-90 active:translate-y-px"
              onClick={createKey}
            >
              Try again
            </button>
          )
        ) : (
          <>
            <div className="flex items-center justify-end gap-2 mb-2.5">
              {method === "script" && <OsSelect current={os} onSelect={setOs} />}
              <MethodSelect current={method} onSelect={setMethod} />
            </div>
            <div className="relative">
              <pre className="font-mono text-[12px] leading-[1.7] text-ink whitespace-pre-wrap break-all border border-line rounded-btn bg-canvas pl-4 pr-12 py-3 m-0 shadow-track">
                {cmd.split("\n").map((line, i) => (
                  <span key={i} className="block">
                    <span className="text-faint select-none">$ </span>
                    {line}
                  </span>
                ))}
              </pre>
              <CopyIconButton onClick={copy} copied={copied} />
            </div>
            {note && <p className="mt-2 text-2xs text-faint leading-relaxed">{note}</p>}
            <div className="mt-3 flex items-center gap-2 flex-wrap">
              <span className="text-2xs text-muted">paste this key when setup asks for it:</span>
              <code className="font-mono text-ui text-ink break-all">{key}</code>
              <button className="btn" onClick={copyKey}>
                {keyCopied ? "copied ✓" : "copy key"}
              </button>
            </div>
            {keyCopyFailed && (
              <p className="mt-2 text-2xs text-faint leading-relaxed" role="alert">
                Couldn&apos;t copy automatically. Select the key above and copy it by hand.
              </p>
            )}
            <div className="mt-3 flex items-center gap-4 flex-wrap">
              <button
                className="inline-flex items-center gap-2 rounded-btn bg-ink px-5 py-2.5 text-[14px] font-medium text-canvas shadow-btn transition-colors hover:opacity-90 active:translate-y-px"
                onClick={copy}
              >
                {copied ? "copied ✓" : "copy command"}
              </button>
              <span className="text-[10px] text-faint">
                your transcripts stay local; we receive token counts, session details and the
                names of your repo, models, hooks and MCP servers
              </span>
            </div>
            {copyFailed && (
              <p className="mt-2 text-[10px] text-faint leading-relaxed" role="alert">
                Couldn&apos;t copy automatically. Select the command above and press{" "}
                <kbd className="font-mono">⌘/Ctrl + C</kbd>.
              </p>
            )}
          </>
        )}

        {err && (
          <p className="mt-3 text-[11px] text-warn" role="alert">
            {err}
          </p>
        )}
      </div>

      {/* step 2 — live status */}
      {(phase === "ready" || phase === "received") && (
        <div className="border-t border-hair pt-5" aria-live="polite">
          <div className="text-[10px] uppercase tracking-label text-muted mb-3">
            2 · send Claude Code a message
          </div>
          {phase === "ready" ? (
            <>
              <div className="flex items-center gap-2.5 text-[13px] text-muted">
                <span className="inline-block h-2 w-2 rounded-full bg-warn animate-pulse" />
                waiting for your first session…
              </div>
              {waitedLong && (
                <div className="mt-3 text-[11px] text-faint leading-relaxed max-w-md">
                  <p>
                    Nothing yet? A report is sent after each reply from Claude and when the session
                    ends, from any folder. Send Claude Code a message and give it a moment.
                  </p>
                  <p className="mt-2">
                    Still nothing? This command says what is wrong:{" "}
                    <code className="font-mono text-ink break-words">{statusCommand(method)}</code>
                  </p>
                  <Link
                    href="/"
                    className="mt-2 inline-block underline hover:text-ink transition-colors"
                  >
                    Go to dashboard anyway →
                  </Link>
                </div>
              )}
            </>
          ) : (
            <div className="flex items-center gap-3 flex-wrap">
              <span className="text-[13px] text-ink">✓ first session received!</span>
              <Link
                href="/"
                className="inline-flex items-center gap-2 rounded-btn bg-ink px-5 py-2.5 text-[14px] font-medium text-canvas shadow-btn transition-colors hover:opacity-90 active:translate-y-px"
              >
                Go to dashboard →
              </Link>
            </div>
          )}
        </div>
      )}

      {/* step 3 — optional history import (once a key exists) */}
      {key && (phase === "ready" || phase === "received") && (
        <div className="border-t border-hair pt-5">
          <div className="text-[10px] uppercase tracking-label text-muted mb-2.5">
            3 · import past sessions <span className="text-faint normal-case tracking-normal">(optional)</span>
          </div>
          <p className="text-[12px] text-muted leading-relaxed max-w-md mb-3">
            Already used Claude Code before installing? Pull your existing sessions in with one
            command, and your dashboard starts full instead of empty.
          </p>
          <BackfillCommand apiUrl={API_URL} method={method} />
        </div>
      )}
    </div>
  );
}
