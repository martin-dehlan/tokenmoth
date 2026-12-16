import type { Locale } from "@/lib/i18n";

// Central legal/compliance config — single source of truth for Impressum,
// Datenschutzerklärung and the subprocessor list. Operator data, retention
// periods and subprocessor DPAs are filled in (provider DPAs are standard
// Art. 28 GDPR agreements accepted in each provider's dashboard).

/** Operator ("Verantwortlicher" / §5 DDG). */
export const operator = {
  legalName: "Martin Dehlan",
  /** Rechtsform: Einzelunternehmer / GbR / UG (haftungsbeschränkt) … */
  legalForm: "Einzelunternehmer",
  street: "Am Breiten Luch 46", // ladungsfähige Anschrift, kein Postfach
  postalCity: "13053 Berlin",
  country: "Deutschland",
  email: "legal@tokenmoth.com", // forwards to operator inbox
  phone: "", // none — fast contact via e-mail (+ contact form); see note in #118
  /** USt-IdNr. falls vorhanden, sonst Kleinunternehmer-Hinweis (§19 UStG). */
  vatId: "", // none — Kleinunternehmer §19 UStG
  kleinunternehmer: true,
} as const;

export const site = {
  name: "TokenMoth",
  domain: "tokenmoth.com",
  url: "https://tokenmoth.com",
  repo: "https://github.com/martin-dehlan/tokenmoth",
} as const;

/** Last substantive edit of the legal texts (manually bumped). */
export const lastUpdated = "2026-12-16";

export type Subprocessor = {
  name: string;
  purpose: Record<Locale, string>;
  /** Where personal data is processed. */
  region: Record<Locale, string>;
  /** Drittlandtransfer-Mechanismus, falls außerhalb EU/EWR. */
  transfer: Record<Locale, string>;
  /** AVV/DPA basis under Art. 28 GDPR. */
  dpa: string;
};

export const subprocessors: Subprocessor[] = [
  {
    name: "Supabase",
    purpose: {
      de: "Authentifizierung & Datenbank (Account, Nutzungsdaten)",
      en: "Authentication and database (account, usage data)",
    },
    region: {
      de: "EU (Irland, eu-west-1)",
      en: "EU (Ireland, eu-west-1)",
    },
    transfer: {
      de: "EU-Region — kein Drittlandtransfer",
      en: "EU region, no transfer to a third country",
    },
    dpa: "AVV nach Art. 28 DSGVO (Supabase DPA)",
  },
  {
    name: "Render",
    purpose: {
      de: "Hosting der API (api.tokenmoth.com), Server-Logs",
      en: "Hosting of the API (api.tokenmoth.com), server logs",
    },
    region: {
      de: "EU (Frankfurt)",
      en: "EU (Frankfurt)",
    },
    transfer: {
      de: "Verarbeitung in EU-Region; US-Anbieter — SCC (Render DPA)",
      en: "Processed in an EU region. US provider, SCC (Render DPA)",
    },
    dpa: "AVV nach Art. 28 DSGVO (Render DPA)",
  },
  {
    name: "Vercel",
    purpose: {
      de: "Hosting der Web-App (tokenmoth.com, app.tokenmoth.com) und Weiterleitung der Software-Downloads (get.tokenmoth.com), Server-Logs",
      en: "Hosting of the web app (tokenmoth.com, app.tokenmoth.com) and redirects for the software downloads (get.tokenmoth.com), server logs",
    },
    region: {
      de: "Weltweites Edge-Netzwerk; Unternehmenssitz USA",
      en: "Worldwide edge network, company based in the USA",
    },
    transfer: {
      de: "EU-US Data Privacy Framework; SCC (Vercel DPA)",
      en: "EU-US Data Privacy Framework, SCC (Vercel DPA)",
    },
    dpa: "AVV nach Art. 28 DSGVO (Vercel DPA)",
  },
  {
    name: "GitHub (Microsoft)",
    purpose: {
      de: "Bereitstellung der CLI-Downloads (GitHub Releases) und Install-Skripte",
      en: "CLI downloads (GitHub Releases) and install scripts",
    },
    region: {
      de: "USA / weltweites CDN",
      en: "USA / worldwide CDN",
    },
    transfer: {
      de: "EU-US Data Privacy Framework; SCC",
      en: "EU-US Data Privacy Framework, SCC",
    },
    dpa: "GitHub Data Protection Agreement",
  },
  {
    name: "PostHog",
    purpose: {
      de: "Produkt-Analytics (nur nach Einwilligung)",
      en: "Product analytics (only with consent)",
    },
    region: {
      de: "EU (eu.i.posthog.com)",
      en: "EU (eu.i.posthog.com)",
    },
    transfer: {
      de: "EU-Region — kein Drittlandtransfer",
      en: "EU region, no transfer to a third country",
    },
    dpa: "AVV nach Art. 28 DSGVO (PostHog DPA)",
  },
  {
    name: "Anthropic",
    purpose: {
      de: "Claude Code erzeugt die Nutzungsdaten lokal, in Claude Desktop übergibt Claude sie an unser lokales Tool; TokenMoth sendet keine Transcripts/PII an Anthropic",
      en: "Claude Code creates the usage data locally. In Claude Desktop, Claude passes it to our local tool. TokenMoth sends no transcripts/PII to Anthropic",
    },
    region: {
      de: "USA (nur clientseitig durch Nutzer:in selbst)",
      en: "USA (only on the client, by the user)",
    },
    transfer: {
      de: "kein Transfer durch TokenMoth",
      en: "no transfer by TokenMoth",
    },
    dpa: "keine Auftragsverarbeitung durch TokenMoth",
  },
];
