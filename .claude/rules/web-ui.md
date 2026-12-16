---
paths:
  - "frontend/app/**/*.tsx"
  - "frontend/components/**/*.tsx"
  - "frontend/app/globals.css"
  - "frontend/tailwind.config.ts"
---

# UI rules (loaded when you touch a page, component or the token file)

What must hold on every UI edit; the `lean-web-ui` skill has the reasons, motion table, states, copy and a11y. The edit hook runs `scripts/check_web_ui_rules.mjs` on the file and hands its findings back.
A new screen, page or tool, or a theme change, follows the app's `DESIGN.md`; without one, or with one that says "Recorded from code, not picked", load `ui-direction` first (the owner picks the direction).

- Colors, radii, font sizes from the tokens: CSS variables in `frontend/app/globals.css` (light and `.dark`), exposed as Tailwind 3 classes in `frontend/tailwind.config.ts` (`bg-surface`, `text-muted`, `text-danger`): no palette, black/white or arbitrary-value classes, no inline `style` colors, no `dark:` in feature components. A missing size or status color becomes a variable plus a `theme.extend` entry.
- No component library here (no shadcn, no `components/ui/`): reuse the components in `frontend/components/`; adding a primitive library is an owner decision.
- Never: gradients, `backdrop-blur`, shadows above `shadow-sm`, more than two nested cards, emoji as icons, decorative icons, more than one primary button.
- Every data view has data, loading (skeleton / `loading.tsx`), empty (one CTA) and error (calm line + retry). A refresh keeps the data on screen.
- Icon-only buttons have an accessible name (`aria-label` or an sr-only child); visible focus ring; keyboard path for every control; works at 360 px wide.
- Motion 100–300 ms `ease-out`, `opacity`/`transform` only; reduced motion respected.
