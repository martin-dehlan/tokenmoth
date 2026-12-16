"use client";

import { useState } from "react";
import CopyIconButton from "@/components/CopyIconButton";

// One terminal command with its own copy button. Steps get one each: Windows
// PowerShell 5.1 cannot chain commands with `&&`.
export default function CommandLine({ command }: { command: string }) {
  const [state, setState] = useState<"idle" | "copied" | "failed">("idle");

  async function copy() {
    try {
      await navigator.clipboard.writeText(command);
      setState("copied");
      setTimeout(() => setState("idle"), 1600);
    } catch {
      setState("failed");
    }
  }

  return (
    <div>
      <div className="relative">
        <pre className="m-0 whitespace-pre-wrap break-all rounded-btn border border-line bg-canvas py-3 pl-4 pr-12 font-mono text-ui leading-relaxed text-ink">
          <span className="select-none text-faint">$ </span>
          {command}
        </pre>
        <CopyIconButton onClick={copy} copied={state === "copied"} />
      </div>
      {state === "failed" && (
        <p className="mt-2 text-2xs text-faint" role="alert">
          Couldn&apos;t copy automatically. Select the command and press ⌘/Ctrl + C.
        </p>
      )}
    </div>
  );
}
