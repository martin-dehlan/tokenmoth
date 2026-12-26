import type { Metadata } from "next";
import { notFound } from "next/navigation";
import LegalShell from "@/components/LegalShell";
import { operator, subprocessors, site } from "@/lib/legal";
import { locales, isLocale, type Locale } from "@/lib/i18n";

export const dynamicParams = false;
export function generateStaticParams() {
  return locales.map((locale) => ({ locale }));
}

const TITLE: Record<Locale, string> = { en: "Privacy policy", de: "Datenschutzerklärung" };

export async function generateMetadata(props: { params: Promise<{ locale: string }> }): Promise<Metadata> {
  const params = await props.params;
  const l = isLocale(params.locale) ? params.locale : "en";
  return { title: `${TITLE[l]} — TokenMoth`, robots: { index: true, follow: true } };
}

function Op({ value }: { value: string }) {
  return <>{value}</>;
}

const RECIPIENTS: Record<Locale, string> = {
  en: "Recipients and processors",
  de: "Empfänger und Auftragsverarbeiter",
};

function SubprocessorTable({ locale }: { locale: Locale }) {
  const h =
    locale === "de"
      ? ["Dienst", "Zweck", "Region", "Transfer"]
      : ["Service", "Purpose", "Region", "Transfer"];
  return (
    <div className="overflow-x-auto" tabIndex={0} role="region" aria-label={RECIPIENTS[locale]}>
      <table>
        <thead>
          <tr>
            {h.map((x) => (
              <th key={x}>{x}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {subprocessors.map((s) => (
            <tr key={s.name}>
              <td>{s.name}</td>
              <td>{s.purpose[locale]}</td>
              <td>{s.region[locale]}</td>
              <td>{s.transfer[locale]}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function En() {
  return (
    <>
      <h2>1. Controller</h2>
      <p>
        Controller for data processing on {site.domain} within the meaning of the GDPR:
        <br />
        <Op value={operator.legalName} />, <Op value={operator.street} />,{" "}
        <Op value={operator.postalCity} />, {operator.country}
        <br />
        Email: <a href={`mailto:${operator.email}`}>{operator.email}</a>
        <br />
        Full details in the <a href="/en/impressum">legal notice</a>.
      </p>

      <h2>2. What data we process</h2>
      <h3>a) Account & authentication</h3>
      <p>
        When you sign in (OAuth login via Supabase) we process your email address and a user ID.
        Supabase also stores the name, username and profile picture address that Google or GitHub
        sends with your sign-in, and can store the IP address and browser identifier for each login
        session. We do not use this data in the dashboard.
        Legal basis: performance of a contract (Art. 6(1)(b) GDPR).
      </p>
      <h3>b) Usage / telemetry data</h3>
      <p>
        TokenMoth records metrics about your use of Claude Code. If you set up our tool in Claude
        Desktop, it also records metrics about your use of Claude Desktop. The TokenMoth CLI on your computer sends them to our API with your API key.
        It does so in three ways:
      </p>
      <ul>
        <li>
          The locally installed hook sends a summary of each Claude Code session. It updates the
          summary after each reply and when the session ends.
        </li>
        <li>
          The command <code>tokenmoth backfill</code> sends the same summary for earlier Claude Code
          sessions when you run it.
        </li>
        <li>
          The Claude Desktop tool (the MCP server <code>tokenmoth mcp</code>) sends a shorter summary
          when Claude calls it in a session.
        </li>
      </ul>
      <p>The summary of a Claude Code session contains:</p>
      <ul>
        <li>the session ID</li>
        <li>the name of the repository or, outside a Git repository, of the folder</li>
        <li>the names of the models used</li>
        <li>
          token counts in total and per turn, and per model split by subagent use, fast mode, prompt
          size and cache type
        </li>
        <li>the number of turns and the size of the first request</li>
        <li>the names of hooks and plugins, with their estimated token overhead</li>
        <li>
          the names of the MCP servers Claude Code has loaded in the project, even if the session did
          not use them, and the number of calls per server
        </li>
        <li>the version of the TokenMoth CLI and of its counting method</li>
        <li>for earlier sessions, the time they ended (otherwise our server records the time)</li>
      </ul>
      <p>
        The Claude Desktop tool sends the session ID, token counts in total, the model name, the
        project or folder name if Claude gives one, a fixed label for Claude Desktop and the CLI
        version. Our server records the time.
      </p>
      <p>
        Only if you turn it on with <code>tokenmoth limits on</code>, the CLI also sends how much of
        your 5-hour and weekly Claude limit is used, in percent, and when each limit resets, with the
        session ID and the repository or folder name. It sends this whenever a percentage changes. Our
        server records the time and estimates the share of each repository.{" "}
        <code>tokenmoth limits off</code> deletes this data.
      </p>
      <p>
        Our server calculates the estimated cost of every session from this data. If you merge repositories
        into a group, in the dashboard or with <code>tokenmoth group</code>, we also store the
        group&apos;s name and its repositories. We also store the monthly budget you set in the
        dashboard and the names you give your API keys.
      </p>
      <p>
        <strong>Transcripts/source code are not transmitted.</strong> Legal basis: performance of a
        contract (Art. 6(1)(b) GDPR). For the CLI version it is our legitimate interest in seeing
        which versions are in use (Art. 6(1)(f) GDPR); you can object to this (section 6).
      </p>
      <h3>c) Server logs</h3>
      <p>
        When you access the website, technically necessary data (e.g. IP address, timestamp,
        user agent) is processed by our hosting provider. If deleting the sign-in account fails for
        good during an account deletion, the API logs that account&apos;s user ID (not the email
        address) so we can complete the deletion. Legal basis: legitimate interest in operation and
        security (Art. 6(1)(f) GDPR).
      </p>
      <h3>d) Product analytics (consent only)</h3>
      <p>
        With your consent we use PostHog to analyse usage and improve TokenMoth. Without consent no
        analytics take place. Legal basis: consent (Art. 6(1)(a) GDPR, § 25(1) TDDDG). You can
        withdraw consent at any time via <em>Cookie settings</em> in the footer.
      </p>
      <h2>3. Cookies & local storage</h2>
      <p>
        Technically necessary cookies are set on the basis of § 25(2) TDDDG without consent. They
        handle your sign-in, keep your Supabase login session and, on the dashboard, remember your
        time zone for one year, so our server can show charts in your local time. Optional analytics cookies and similar
        entries in local and session storage (PostHog, and a note in this tab of which budget warning
        was already counted) are only set after your consent.
      </p>
      <p>
        We also store these settings locally in your browser (local storage), each only once you make
        the choice, on the same basis (§ 25(2) TDDDG). The entries are not sent to us:
      </p>
      <ul>
        <li>your cookie/analytics choice (<code>tm_consent_v1</code>)</li>
        <li>light or dark theme (<code>theme</code>)</li>
        <li>
          the Claude plan you pick in settings, with its name and price (<code>tm_plan</code>)
        </li>
        <li>
          merge suggestions you dismissed, with the names of the repositories concerned (
          <code>tm_dismissed_merges</code>)
        </li>
      </ul>
      <p>
        These entries stay until you clear the site data in your browser. Choosing
        &ldquo;None&rdquo; as your plan also removes the plan. If you delete your account, the
        dismissed merge suggestions are also removed from the browser you use to do so.
      </p>

      <h2>4. Recipients / processors</h2>
      <p>
        To provide the service we use the following providers. Data processing agreements under
        Art. 28 GDPR are in place with each:
      </p>
      <SubprocessorTable locale="en" />

      <h2>5. Retention</h2>
      <p>
        We store account and usage data for as long as your account exists. Deleting your account in
        settings removes your sign-in account (email address, user ID and
        linked OAuth login), your API keys and all usage data. Signing in again later starts a new,
        empty account. Statutory retention obligations (e.g. tax law for invoices) remain
        unaffected. Specific retention periods: usage data is kept until you delete your account;
        server logs are deleted after 14 days; invoice data is retained for 10 years under statutory
        tax law (§ 147 AO, § 14b UStG).
      </p>

      <h2>6. Your rights</h2>
      <p>Under the GDPR you have in particular the following rights:</p>
      <ul>
        <li>access to the data stored about you (Art. 15)</li>
        <li>rectification of inaccurate data (Art. 16)</li>
        <li>erasure (Art. 17) — directly via &ldquo;Delete account&rdquo; in settings</li>
        <li>restriction of processing (Art. 18)</li>
        <li>data portability / export (Art. 20) — via the export function in the dashboard</li>
        <li>objection to processing based on legitimate interests (Art. 21)</li>
        <li>withdrawal of consent with effect for the future (Art. 7(3))</li>
      </ul>
      <p>
        An email to <a href={`mailto:${operator.email}`}>{operator.email}</a> is sufficient to
        exercise these. You also have the right to lodge a complaint with a supervisory authority.
      </p>

      <h2>7. Changes</h2>
      <p>
        We adapt this privacy policy when processing changes. The version published on this page
        applies.
      </p>
    </>
  );
}

function De() {
  return (
    <>
      <h2>1. Verantwortlicher</h2>
      <p>
        Verantwortlich für die Datenverarbeitung auf {site.domain} im Sinne der DSGVO:
        <br />
        <Op value={operator.legalName} />, <Op value={operator.street} />,{" "}
        <Op value={operator.postalCity} />, {operator.country}
        <br />
        E-Mail: <a href={`mailto:${operator.email}`}>{operator.email}</a>
        <br />
        Die vollständigen Angaben finden sich im <a href="/de/impressum">Impressum</a>.
      </p>

      <h2>2. Welche Daten wir verarbeiten</h2>
      <h3>a) Account & Authentifizierung</h3>
      <p>
        Bei der Anmeldung (Login über einen OAuth-Anbieter via Supabase) verarbeiten wir deine
        E-Mail-Adresse und eine Nutzer-ID. Supabase speichert außerdem den Namen, den Nutzernamen und
        die Adresse des Profilbilds, die Google oder GitHub bei der Anmeldung übermittelt, und kann zu
        jeder Login-Sitzung die IP-Adresse und die Browserkennung speichern. Im Dashboard verwenden
        wir diese Daten nicht. Rechtsgrundlage: Vertragserfüllung (Art. 6 Abs. 1 lit. b DSGVO).
      </p>
      <h3>b) Nutzungs-/Telemetriedaten</h3>
      <p>
        TokenMoth erfasst Kennzahlen zu deiner Nutzung von Claude Code. Wenn du unser Tool in Claude
        Desktop einrichtest, erfasst es auch Kennzahlen zu deiner Nutzung von Claude Desktop. Die TokenMoth-CLI auf deinem Computer sendet sie mit deinem
        API-Schlüssel an unsere API. Das geschieht auf drei Wegen:
      </p>
      <ul>
        <li>
          Der lokal installierte Hook sendet eine Zusammenfassung jeder Claude-Code-Session. Er
          aktualisiert sie nach jeder Antwort und am Ende der Session.
        </li>
        <li>
          Der Befehl <code>tokenmoth backfill</code> sendet die gleiche Zusammenfassung für frühere
          Claude-Code-Sessions, wenn du ihn ausführst.
        </li>
        <li>
          Das Tool für Claude Desktop (der MCP-Server <code>tokenmoth mcp</code>) sendet eine kürzere
          Zusammenfassung, wenn Claude es in einer Session aufruft.
        </li>
      </ul>
      <p>Die Zusammenfassung einer Claude-Code-Session enthält:</p>
      <ul>
        <li>die Session-ID</li>
        <li>den Namen des Repositorys oder, außerhalb eines Git-Repositorys, des Ordners</li>
        <li>die Namen der verwendeten Modelle</li>
        <li>
          Token-Anzahlen insgesamt und pro Turn sowie pro Modell, dort aufgeteilt nach
          Subagent-Nutzung, Fast Mode, Prompt-Größe und Cache-Art
        </li>
        <li>die Anzahl der Turns und die Größe der ersten Anfrage</li>
        <li>die Namen von Hooks und Plugins mit ihrem geschätzten Token-Overhead</li>
        <li>
          die Namen der MCP-Server, die Claude Code im Projekt geladen hat, auch wenn die Session sie
          nicht genutzt hat, und die Anzahl der Aufrufe je Server
        </li>
        <li>die Version der TokenMoth-CLI und ihrer Zählweise</li>
        <li>
          bei früheren Sessions den Zeitpunkt, an dem sie endeten (sonst hält unser Server den
          Zeitpunkt fest)
        </li>
      </ul>
      <p>
        Das Tool für Claude Desktop sendet die Session-ID, Token-Anzahlen insgesamt, den Modellnamen,
        den Projekt- oder Ordnernamen, falls Claude einen angibt, eine feste Kennzeichnung für Claude
        Desktop und die CLI-Version. Den Zeitpunkt hält unser Server fest.
      </p>
      <p>
        Nur wenn du es mit <code>tokenmoth limits on</code> einschaltest, sendet die CLI außerdem, wie
        viel Prozent deines 5-Stunden- und deines Wochenlimits bei Claude verbraucht sind und wann
        jedes Limit zurückgesetzt wird, zusammen mit der Session-ID und dem Namen des Repositorys oder
        Ordners. Sie sendet das, sobald sich ein Prozentwert ändert. Unser Server hält den Zeitpunkt
        fest und schätzt den Anteil jedes Repositorys. <code>tokenmoth limits off</code> löscht diese
        Daten.
      </p>
      <p>
        Die geschätzten Kosten jeder Session berechnet unser Server aus diesen Daten. Fasst du
        Repositories zu einer Gruppe zusammen, im Dashboard oder mit{" "}
        <code>tokenmoth group</code>, speichern wir auch den Namen der Gruppe und ihre Repositories.
        Außerdem speichern wir das Monatsbudget, das du im Dashboard festlegst, und die Namen, die du
        deinen API-Schlüsseln gibst.
      </p>
      <p>
        <strong>Transcripts/Quellcode-Inhalte werden nicht übertragen.</strong> Rechtsgrundlage:
        Vertragserfüllung (Art. 6 Abs. 1 lit. b DSGVO). Für die CLI-Version ist es unser
        berechtigtes Interesse zu sehen, welche Versionen im Einsatz sind (Art. 6 Abs. 1 lit. f
        DSGVO); dagegen kannst du Widerspruch einlegen (Abschnitt 6).
      </p>
      <h3>c) Server-Logs</h3>
      <p>
        Beim Aufruf der Website werden technisch notwendige Daten (z. B. IP-Adresse, Zeitpunkt,
        User-Agent) durch unseren Hosting-Dienstleister verarbeitet. Scheitert bei einer
        Kontolöschung das Löschen des Anmeldekontos endgültig, protokolliert die API dessen
        Nutzer-ID (nicht die E-Mail-Adresse), damit wir die Löschung abschließen können.
        Rechtsgrundlage: berechtigtes Interesse an Betrieb und Sicherheit (Art. 6 Abs. 1 lit. f
        DSGVO).
      </p>
      <h3>d) Produkt-Analytics (nur mit Einwilligung)</h3>
      <p>
        Mit deiner Einwilligung nutzen wir PostHog, um die Nutzung von TokenMoth zu analysieren und
        das Produkt zu verbessern. Ohne Einwilligung findet keine Analyse statt. Rechtsgrundlage:
        Einwilligung (Art. 6 Abs. 1 lit. a DSGVO, § 25 Abs. 1 TDDDG). Du kannst die Einwilligung
        jederzeit über die <em>Cookie-Einstellungen</em> im Footer widerrufen.
      </p>
      <h2>3. Cookies & lokale Speicherung</h2>
      <p>
        Technisch notwendige Cookies setzen wir auf Grundlage von § 25 Abs. 2 TDDDG ohne
        Einwilligung. Sie ermöglichen die Anmeldung, halten deine Login-Sitzung über Supabase aufrecht
        und merken sich im
        Dashboard für ein Jahr deine Zeitzone, damit unser Server Diagramme in deiner Ortszeit
        zeigen kann. Optionale Analytics-Cookies und ähnliche Einträge im Local und Session Storage
        (PostHog sowie ein Vermerk in diesem Tab, welche Budget-Warnung schon gezählt wurde) werden
        erst nach deiner Einwilligung gesetzt.
      </p>
      <p>
        Außerdem speichern wir diese Einstellungen lokal in deinem Browser (Local Storage), jeweils
        erst, wenn du die Auswahl triffst, auf derselben Grundlage (§ 25 Abs. 2 TDDDG). Die
        Einträge werden nicht an uns übertragen:
      </p>
      <ul>
        <li>
          deine Cookie-/Analytics-Entscheidung (<code>tm_consent_v1</code>)
        </li>
        <li>helles oder dunkles Design (<code>theme</code>)</li>
        <li>
          der Claude-Tarif, den du in den Einstellungen wählst, mit Name und Preis (
          <code>tm_plan</code>)
        </li>
        <li>
          Vorschläge zum Zusammenführen, die du ausgeblendet hast, mit den Namen der betroffenen
          Repositories (<code>tm_dismissed_merges</code>)
        </li>
      </ul>
      <p>
        Diese Einträge bleiben, bis du die Websitedaten in deinem Browser löschst. Wählst du als
        Tarif &bdquo;None&ldquo;, wird auch der Tarif entfernt. Löschst du dein Konto, werden die ausgeblendeten Vorschläge auch aus dem Browser entfernt, in dem du das
        tust.
      </p>

      <h2>4. Empfänger / Auftragsverarbeiter</h2>
      <p>
        Zur Bereitstellung des Dienstes setzen wir folgende Dienstleister ein. Mit ihnen bestehen
        Verträge zur Auftragsverarbeitung nach Art. 28 DSGVO:
      </p>
      <SubprocessorTable locale="de" />

      <h2>5. Speicherdauer</h2>
      <p>
        Account- und Nutzungsdaten speichern wir, solange dein Konto besteht. Löschst du dein Konto
        in den Einstellungen, werden gelöscht: dein Anmeldekonto (E-Mail-Adresse,
        Nutzer-ID und verknüpfter OAuth-Login), deine API-Schlüssel und alle Nutzungsdaten. Meldest
        du dich später erneut an, entsteht ein neues, leeres Konto. Gesetzliche Aufbewahrungsfristen
        (z. B. steuerrechtlich für Rechnungen) bleiben unberührt. Konkrete Löschfristen: Nutzungsdaten bis
        zur Kontolöschung, Server-Logs nach 14 Tagen, Rechnungsdaten 10 Jahre (§ 147 AO, § 14b UStG).
      </p>

      <h2>6. Deine Rechte</h2>
      <p>Dir stehen nach der DSGVO insbesondere folgende Rechte zu:</p>
      <ul>
        <li>Auskunft über die zu dir gespeicherten Daten (Art. 15)</li>
        <li>Berichtigung unrichtiger Daten (Art. 16)</li>
        <li>Löschung (Art. 17) — direkt über „Account löschen“ in den Einstellungen</li>
        <li>Einschränkung der Verarbeitung (Art. 18)</li>
        <li>Datenübertragbarkeit / Export (Art. 20) — über die Export-Funktion im Dashboard</li>
        <li>Widerspruch gegen Verarbeitung auf Basis berechtigter Interessen (Art. 21)</li>
        <li>Widerruf erteilter Einwilligungen mit Wirkung für die Zukunft (Art. 7 Abs. 3)</li>
      </ul>
      <p>
        Zur Ausübung genügt eine E-Mail an{" "}
        <a href={`mailto:${operator.email}`}>{operator.email}</a>. Außerdem steht dir ein
        Beschwerderecht bei einer Datenschutz-Aufsichtsbehörde zu.
      </p>

      <h2>7. Änderungen</h2>
      <p>
        Wir passen diese Datenschutzerklärung an, wenn sich die Datenverarbeitung ändert. Es gilt die
        jeweils auf dieser Seite veröffentlichte Fassung.
      </p>
    </>
  );
}

export default async function Datenschutz(props: { params: Promise<{ locale: string }> }) {
  const params = await props.params;
  if (!isLocale(params.locale)) notFound();
  const locale = params.locale;
  return (
    <LegalShell locale={locale} slug="datenschutz" title={TITLE[locale]}>
      {locale === "de" ? <De /> : <En />}
    </LegalShell>
  );
}
