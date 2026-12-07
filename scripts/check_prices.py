#!/usr/bin/env python3
# skills@733d6e6 (managed by skills/sync.sh, edit it there)
"""Checks every price, plan name and trial length in public copy against the app's facts file.

Store texts and landing copy quote prices typed from memory unless something compares them with
the real ones: a listing said "lifetime €79" for a €79.99 plan in every locale. The facts file
(store/facts.json, git-workflow references/price-check.md) holds what the stores sell; this
script reads the copy files it is given, all locales, and fails on any quote that is not there.

Usage: python3 scripts/check_prices.py [--facts store/facts.json] FILE...
       run from the app root (Windows: python). FILE is Markdown or text (.md, .txt; struck
       ~~text~~ on one line is skipped, the old value of an edit table), HTML (.html, .htm: the
       visible text and the description meta tags; inline tags join, other tags separate) or
       JSON (.json, .arb: every string value; keys and ARB @ metadata skipped). All UTF-8.

What it reads, in every language:
  price        a number with a currency on one side: €79.99, 79,99 €, € 79,99, 1.299 kr, USD 5,
               $4.99, 4.99 US$, 79,– € (space, NBSP, narrow NBSP, thin space or nothing between).
               `,` and `.` are decimal marks before one or two digits and thousands marks
               before three; spaces and apostrophe group thousands; `,-` or `.–` mark whole units.
               A number without a currency (1.2, 24/7, 2026) is not a price, nor one before a
               sign that touches the next number and not it ("Since 2019 €4.99"); TRY and CAD, which are
               also words, count only when the facts hold that currency. The amount must equal a
               plan price, or an entry of other_amounts, in one of the currencies the sign can
               mean ($ is any dollar, kr any krona or krone, ¥ yen or yuan): €79 against €79.99
               fails.
  trial        a number of days or weeks (7-day, 7 days, 7 Tage, 14 días, 1 week) in a sentence
               with a trial word (trial, test..., essai, prova, prueba, Probe...; not tested,
               tests, tester, testimonials, testament), or a try verb (try, essayez, pruébalo,
               experimente, provalo) with a free word or "for" in the sentence ("Try it for 7
               days"; not "Try our 7-day challenge"), or with "free" (gratis, kostenlos,
               gratuit) after it ("7 days free", "for free", "lang kostenlos") or before it with
               for, für, por, ... ("free for 7 days"; not "Free 30 days of history"), must be the
               trial_days of a plan.
  plan name    the words all plan names start with, with their case (the longest shared prefix,
               "Acme Pro" from "Acme Pro Monthly" and "Acme Pro Yearly"), followed by a period
               word in any case (Monthly, Annual, Lifetime, Jährlich, ...), must be one plan's name;
               an upper-case line is also read with the prefix in upper case.

An app that sells nothing has "plans": [] and says why in "no_plans_reason". Its copy then
passes only without a price (an amount in other_amounts, such as a third-party price the app
shows on purpose, still passes), without a trial claim and without a plan name: a capitalised
Pro, Premium, Plus, Gold, Platinum, VIP, Ultra or Elite (Pro+ too) followed by a plan word in
any case, plural too (plan, subscription, membership, tier, version, Abo, Mitgliedschaft, ...),
or, except Plus, by a capitalised period word (Monthly, Lifetime, Jährlich, ...); or a plan word
followed by a capitalised tier word (Plan Pro, Plano Pro, abonnement Premium). A pair right
after a negation in the same clause ("No Pro plan", "You don't need a Pro plan", "Kein Pro-Abo",
"Não há plano Pro", up to three words between and no and/or/but or with/in/mit/avec/con/no...
among them) is not read; "no" right before a plan word first is Portuguese "in the".

"allowed_phrases" (optional, any app) lists true sentences, or their distinctive parts, of at
least 8 characters: a plan-name or trial hit inside an occurrence of one, longer than the hit
(any case, any run of spaces), is not reported. A price never is: an amount that is no plan price goes in other_amounts.

Exit 0: every quote matches.
Exit 1: a quote does not match; each is listed with file and line (JSON: key path).
Exit 2: usage, an unreadable or non-UTF-8 file, or no valid facts file, empty plans without
        no_plans_reason included (the message says what to fix; prices are confirmed in the
        purchase dashboard or the store console).
"""

import html
import json
import re
import sys
import unicodedata
from decimal import Decimal, InvalidOperation

if hasattr(sys.stdout, "reconfigure"):  # a cp1252 or ascii console must still print € and names
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.stderr.reconfigure(encoding="utf-8", errors="replace")

DOLLARS = {"USD", "CAD", "AUD", "NZD", "HKD", "SGD", "MXN"}
KRONA = {"SEK", "NOK", "DKK", "ISK"}
# Signs and words; longer ones first so "US$" is not read as "$".
SIGNS = {
    "US$": {"USD"}, "CA$": {"CAD"}, "C$": {"CAD"}, "AU$": {"AUD"}, "A$": {"AUD"}, "NZ$": {"NZD"},
    "HK$": {"HKD"}, "S$": {"SGD"}, "MX$": {"MXN"}, "R$": {"BRL"}, "$": DOLLARS,
    "€": {"EUR"}, "£": {"GBP"}, "¥": {"JPY", "CNY"}, "₹": {"INR"}, "₩": {"KRW"}, "₺": {"TRY"},
    "zł": {"PLN"}, "Kč": {"CZK"}, "kr": KRONA, "kr.": KRONA,
    "euro": {"EUR"}, "euros": {"EUR"}, "Euro": {"EUR"}, "Euros": {"EUR"},
    "dollar": DOLLARS, "dollars": DOLLARS,
}
ISO = {"EUR", "USD", "GBP", "CHF", "JPY", "CNY", "CAD", "AUD", "NZD", "HKD", "SGD", "MXN", "BRL",
       "SEK", "NOK", "DKK", "ISK", "PLN", "CZK", "HUF", "RON", "INR", "KRW", "TRY", "ZAR", "ILS",
       "AED", "SAR"}
_cur = sorted(list(SIGNS) + sorted(ISO), key=len, reverse=True)
# A letter sign or code stands alone (not "kr" in "Krone" or "EUR" in "EUROPE").
CUR = "(?:" + "|".join(
    rf"(?<![^\W\d_]){re.escape(c)}(?![^\W\d_])" if c[0].isalpha() else re.escape(c) for c in _cur) + ")"
SPACES = " \u00a0\u202f\u2009"   # space, NBSP, narrow NBSP, thin space
SP = f"[{SPACES}]?"
# `79,99`, `1.299,99`, `1 299`, and whole units written `79,-` or `79.–`
CENTS = r"(?:[.,]\d{1,2}|[.,][-\u2013])"
NUM = (rf"(?<![\d.,'’])(\d{{1,3}}(?:[{SPACES}'’.,]\d{{3}})+{CENTS}?|\d+{CENTS}?)"
       r"(?![\d]|[.,]\d)")
BEFORE = re.compile(rf"({CUR}){SP}$")
AFTER = re.compile(rf"^{SP}({CUR})")
NUMBER = re.compile(NUM)
# A sign after a number that touches the next number (which has no sign of its own) and not the
# one before belongs to the next: "Since 2019 €4.99", "v1.2 €4.99". Otherwise it stays with the
# number before ("79 € 12 Monate", "79 EUR 2026") and the next number does not read it too.
NEXT_NUMBER = re.compile(rf"{SP}{NUM}(?!{SP}{CUR})")  # used with match(pos): no ^
# ISO codes that are also words ("TRY 7 DAYS FREE" in an upper-case headline) count only when
# the facts file holds that currency.
WORDLIKE = {"TRY", "CAD"}

DAY = {"day": 1, "days": 1, "tag": 1, "tage": 1, "tagen": 1, "día": 1, "días": 1, "dia": 1,
       "dias": 1, "jour": 1, "jours": 1, "giorno": 1, "giorni": 1, "dag": 1, "dagen": 1,
       "dagar": 1, "dage": 1, "dni": 1, "dzień": 1, "tägig": 1, "tägige": 1, "tägigen": 1,
       "tägiger": 1, "tägiges": 1,
       "week": 7, "weeks": 7, "woche": 7, "wochen": 7, "semana": 7, "semanas": 7, "semaine": 7,
       "semaines": 7, "settimana": 7, "settimane": 7, "weken": 7, "veckor": 7, "vecka": 7}
DURATION = re.compile(rf"(?<![\w.,])(\d{{1,3}})(?:[{SPACES}]|-|\u2011)?("
                      + "|".join(sorted(DAY, key=len, reverse=True)) + r")(?!\w)", re.I)
# A trial sentence holds a trial word, or "free" right beside the duration ("7 days free",
# "free for 7 days"); "Free forever: 30 days of history" is no trial.
# Trial nouns; test and its compounds (Testzugang, Testmonat), not "tested", "tests", "tester",
# "testimonials" or "testament" ("Tested on 30 days of real sessions").
TRIAL = re.compile(r"(?<!\w)(?:trial|essai|prova|prueba|proef\w*|probe\w*"
                   r"|test(?!(?:ed|s|er|ers)(?!\w))(?!imon|ament)\w*)(?!\w)", re.I)
FREE = r"(?:free|gratis|grátis|kostenlos\w*|gratuit\w*)"
# A try verb is a trial word only with a free word or a "for" in the sentence ("Try free 7 days",
# "Try it for 7 days"), not in "Try our 7-day challenge".
TRY = re.compile(r"(?<!\w)(?:try|essaye\w*|pruéba\w*|experimente|experimenta|prov(?:alo|ala|are|ate))(?!\w)", re.I)
TRY_WITH = re.compile(rf"(?<!\w)(?:{FREE}|for|pendant|durante|per|por|für|voor)(?!\w)", re.I)
# "free for 7 days"; "Free 30 days of history" is a quantity, no trial
FREE_BEFORE = re.compile(rf"(?<!\w){FREE}[\s-]+(?:for|für|pendant|per|por|durante|voor)\s+$", re.I)
FREE_AFTER = re.compile(rf"[\s-]+(?:(?:for|lang|long)\s+)?{FREE}(?!\w)", re.I)  # match(pos): "14 days for free"
PERIOD = {"monthly", "yearly", "annual", "annually", "weekly", "quarterly", "lifetime", "month",
          "year", "week", "forever", "monatlich", "jährlich", "jaehrlich", "wöchentlich", "monat",
          "jahr", "mensual", "anual", "mensuel", "annuel", "mensile", "annuale", "mensal",
          "maandelijks", "jaarlijks", "vitalício", "levenslang", "einmalig"}


def die(msg):
    print(f"check_prices: {msg}", file=sys.stderr)
    sys.exit(2)


def read(path):
    try:
        with open(path, "rb") as f:
            raw = f.read()
    except OSError as e:
        die(f"cannot read {path}: {e.strerror}")
    if raw.startswith((b"\xff\xfe", b"\xfe\xff")) or b"\x00" in raw:
        die(f"{path} is UTF-16 or holds NUL bytes: save it as UTF-8 "
            "(PowerShell 5.1: Set-Content -Encoding utf8, not > or Out-File)")
    try:
        return raw.decode("utf-8").lstrip("\ufeff").replace("\r\n", "\n")
    except UnicodeDecodeError as e:
        die(f"{path} is not UTF-8 (byte {e.start}): save it as UTF-8")


def amount(s):
    """'1.299,99' -> 1299.99, '79,99' -> 79.99, '1,299' -> 1299, '1 299' -> 1299."""
    s = re.sub(rf"[{SPACES}'’]|[.,][-\u2013]$", "", s)
    m = re.search(r"[.,](\d{1,2})$", s)
    whole, cents = (s[: m.start()], m.group(1)) if m else (s, "")
    whole = re.sub(r"[.,]", "", whole)
    return Decimal(f"{whole}.{cents}" if cents else whole)


def load_facts(path):
    try:
        facts = json.loads(read(path))
    except json.JSONDecodeError as e:
        die(f"{path}: not JSON (line {e.lineno}): {e.msg}")
    if not isinstance(facts, dict):
        die(f"{path}: the top level is an object with confirmed and plans")
    bad = []

    def placeholders(v, key):
        if isinstance(v, str) and v.lstrip().startswith("<"):
            bad.append(f"{key}: {v!r} is a placeholder: fill in the value read in the dashboard or console")
        elif isinstance(v, dict):
            for k, x in v.items():
                placeholders(x, f"{key}.{k}" if key else str(k))
        elif isinstance(v, list):
            for i, x in enumerate(v):
                placeholders(x, f"{key}[{i}]")
    placeholders({k: v for k, v in facts.items() if k != "about"}, "")
    conf = facts.get("confirmed")
    if not isinstance(conf, str) or not re.match(r"\d{4}-\d{2}-\d{2} \S", conf):
        bad.append('"confirmed" is "YYYY-MM-DD where": the day and the dashboard or console the prices were read in')
    plans = facts.get("plans")
    reason = facts.get("no_plans_reason")
    if not isinstance(plans, list):
        bad.append('"plans" is a list with one object per plan the stores sell, '
                   'or [] with "no_plans_reason" when the app sells nothing')
        plans = []
    elif plans and "no_plans_reason" in facts:
        bad.append('"no_plans_reason" goes with an empty "plans" list only: drop it, or the plans')
    elif not plans and reason is None:
        bad.append('"plans" is empty: list each plan the stores sell, or, when the app sells nothing, '
                   'say why in "no_plans_reason" (price-check.md)')
    elif not plans and not (isinstance(reason, str) and reason.strip()):
        bad.append('"no_plans_reason" says in words why the app sells nothing ("free app: no in-app '
                   'purchases, no paid plan on the website")')
    prices, other, trials, names, ids = {}, {}, set(), [], set()

    def money(into, where, cur, vals):
        if not (isinstance(cur, str) and cur in ISO):
            bad.append(f"{where}: {cur!r} is not a currency code this check knows ({', '.join(sorted(ISO))})")
            return
        for v in vals if isinstance(vals, list) else [vals]:
            try:
                d = Decimal(str(v)) if isinstance(v, (str, int, float)) and not isinstance(v, bool) else None
            except InvalidOperation:
                d = None
            if d is None or not d.is_finite() or d <= 0 or d.as_tuple().exponent < -2:
                bad.append(f"{where} {cur}: {v!r} is not a price (\"79.99\")")
                continue
            into.setdefault(cur, set()).add(d)

    for i, p in enumerate(plans):
        where = f"plans[{i}]"
        if not isinstance(p, dict):
            bad.append(f"{where}: an object with id, name, prices")
            continue
        pid = p.get("id")
        if not isinstance(pid, str) or not pid.strip():
            bad.append(f"{where}: \"id\" is the product or package id")
        elif pid in ids:
            bad.append(f"{where}: id {pid!r} twice")
        ids.add(pid)
        name = p.get("name")
        nl = name if isinstance(name, list) else [name]
        if not nl or not all(isinstance(n, str) and n.strip() for n in nl):
            bad.append(f"{where}: \"name\" is the display name, or a list of them (one per store language)")
        else:
            names += [" ".join(nfc(n).split()) for n in nl]
        pr = p.get("prices")
        if not isinstance(pr, dict) or not pr:
            bad.append(f"{where}: \"prices\" maps a currency to a price: {{\"EUR\": \"79.99\"}}")
        else:
            for cur, vals in pr.items():
                money(prices, where, cur, vals)
        td = p.get("trial_days", 0)
        if not isinstance(td, int) or isinstance(td, bool) or td < 0:
            bad.append(f"{where}: \"trial_days\" is a whole number of days (0 or left out: no trial)")
        elif td:
            trials.add(td)
    extra = facts.get("other_amounts", {})
    if not isinstance(extra, dict):
        bad.append('"other_amounts" maps a currency to amounts the copy may quote that are no plan price')
    else:
        for cur, vals in extra.items():
            money(other, "other_amounts", cur, vals)
    allowed = facts.get("allowed_phrases", [])
    if not isinstance(allowed, list) or not all(isinstance(a, str) for a in allowed):
        bad.append('"allowed_phrases" is a list of true sentences, or their distinctive parts, the check '
                   'reads as a plan name or trial')
        allowed = []
    for i, a in enumerate(allowed):
        if len(" ".join(a.split())) < 8:
            bad.append(f"allowed_phrases[{i}]: {a!r} is shorter than 8 characters: quote the sentence, "
                       "or its distinctive part, not a word")
    if bad:
        print(f"check_prices: {path}: {len(bad)} problem(s)", file=sys.stderr)
        for b in bad:
            print(f"  {b}", file=sys.stderr)
        sys.exit(2)
    return conf, prices, other, trials, names, not plans, tuple(phrase(a) for a in allowed)


def nfc(text):
    """One code point per accented letter: "Não" typed as a + U+0303 equals "Não"."""
    return unicodedata.normalize("NFC", text)


def phrase(text):
    """An allowed phrase as a pattern: its words, any case, any run of spaces between."""
    return re.compile(r"\s+".join(map(re.escape, nfc(text).split())), re.I)


def product(names):
    """The longest word prefix every plan name shares, shorter than each name: 'Acme Pro'."""
    words = [n.split() for n in names]
    if not words:
        return []
    k = min(len(w) for w in words) - 1
    pre = []
    for i in range(max(k, 0)):
        col = {w[i] for w in words}
        if len(col) != 1:
            break
        pre.append(names[0].split()[i])
    return pre


def units(path, text):
    """(where, text) pieces to check: lines with their number, or JSON string values with their key."""
    low = path.lower()
    if low.endswith((".json", ".arb")):
        try:
            data = json.loads(text)
        except json.JSONDecodeError as e:
            die(f"{path}: not JSON (line {e.lineno}): {e.msg}")
        out = []

        arb = low.endswith(".arb")

        def walk(v, key):
            if isinstance(v, str):
                out.extend((f"{path}: {key or '(top)'}", line) for line in v.splitlines() or [""])
            elif isinstance(v, dict):
                for k, x in v.items():
                    if arb and str(k).startswith("@"):  # @key metadata and @@locale are no copy
                        continue
                    walk(x, f"{key}.{k}" if key else str(k))
            elif isinstance(v, list):
                for i, x in enumerate(v):
                    walk(x, f"{key}[{i}]")
        walk(data, "")
        return out
    blank = lambda m: re.sub(r"[^\n]", " ", m.group(0))  # keeps the line numbers
    if low.endswith((".html", ".htm")):
        text = re.sub(r"<(script|style)\b.*?</\1\s*>", blank, text, flags=re.S | re.I)
        text = re.sub(r"<!--.*?-->", blank, text, flags=re.S)
        text = re.sub(META, meta, text)
        # An inline tag joins (`€<span>79</span>.99` is one price); any other tag separates, so
        # table cells and blocks never run into each other. `<[^<>]*>` stays linear on stray `<`.
        text = re.sub(r"<[^<>]*>", tag, text)
        # inline tags join (`€<span>79</span>.99`), except between two digits (`12</span><span>79`)
        text = re.sub(rf"(?<=\d){JOIN}+(?=\d)", " ", text).replace(JOIN, "")
        text = "\n".join(re.sub(rf"[ \t{SPACES}]{{2,}}", " ", html.unescape(line)) for line in text.split("\n"))
    else:
        text = re.sub(r"~~[^\n]*?~~", blank, text)
    return [(f"{path}:{n}", line) for n, line in enumerate(text.split("\n"), 1)]


META = re.compile(r"<meta\b[^<>]*>", re.I)
INLINE = {"a", "abbr", "b", "bdi", "bdo", "data", "em", "i", "mark", "q", "s", "small", "span",
          "strong", "sub", "sup", "time", "u", "wbr"}


def meta(m):
    """The description meta tags, as the text search results show."""
    t = m.group(0)
    kind = re.search(r"""\b(?:name|property)\s*=\s*["']?([\w:]+)""", t, re.I)
    content = re.search(r"""\bcontent\s*=\s*(?:"([^"]*)"|'([^']*)')""", t, re.I)
    keep = kind and kind.group(1).lower() in ("description", "og:description", "twitter:description")
    body = (content.group(1) or content.group(2) or "") if keep and content else ""
    return " | " + body.replace("\n", " ") + " | " + "\n" * t.count("\n")


JOIN = "\x01"  # an inline tag, until we know what it stands between (read() refuses NUL, not this)


def tag(m):
    t = m.group(0)
    name = re.match(r"</?\s*([A-Za-z][\w-]*)", t)
    gap = JOIN if name and name.group(1).lower() in INLINE else " | "
    return gap + "\n" * t.count("\n")


# With no plans, a plan name is a tier word with its case followed by a plan word in any case
# ("Premium plan", "Pro-Abos") or, except Plus (also a conjunction), by a capitalised period word
# ("Pro Monthly"; not "Plus monthly updates", nor German "Pro Monat", per month); or a plan word
# followed by a tier word, the Romance order ("Plan Pro", "abonnement Premium"). The second word
# sits in a lookahead so overlapping pairs are all read ("Pro Plus Plan").
TIERS = r"pro|premium|plus|gold|platinum|vip|ultra|elite"
PAIR_SEP = rf"(?:[{SPACES}]*[-\u2013\u2014][{SPACES}]*|[{SPACES}]+)"  # space, hyphen, en or em dash
TIER = re.compile(rf"(?<![\w-])({TIERS})\+?(?={PAIR_SEP}([^\W\d_]\w*)(?!\w))", re.I)
PLAN_WORD = {"plan", "subscription", "membership", "tier", "version", "abo", "abonnement", "abbonamento",
             "suscripción", "assinatura", "lidmaatschap", "mitgliedschaft", "plano", "forfait"}
TIER_PERIOD = PERIOD - {"month", "year", "week", "monat", "jahr"}
# "piano" is left out: also an English word ("Piano Pro" is a product, not a plan)
PLAN_FIRST = re.compile(rf"(?<![\w-])(plan|plano|forfait|abonnement|suscripción|assinatura|abbonamento)"
                        rf"(?={PAIR_SEP}({TIERS})(?![\w]))", re.I)
# A denial before the pair in the same clause: "No Pro plan", "You do not need a Pro plan",
# "pas d'abonnement Premium". At most three words between, none of them a conjunction or a
# preposition, so "No ads and Premium Monthly" and "No ads in Pro Monthly" are still read: there
# the denial belongs to the ads. "You don't need a Pro plan" denies; "Don't miss Pro Lifetime"
# does not.
NEG = (r"not|never|without|kein|keine|keinen|keinem|keiner|ohne|sans|sin|sem|senza|nessun|nessuna"
       r"|nessuno|geen|zonder|não|nao|non|\w+n['’]t\s+(?:need|require)\w*")
CONJ = (r"(?:and|or|but|plus|und|oder|aber|et|ou|mais|y|o|pero|e|ma|en|maar"
        r"|with|in|on|via|mit|im|avec|dans|con|com|no|na|met|bij)(?![\w'’-])")  # "in-app" is a word


WORD = rf"(?!{CONJ})[^\W\d_][\w'’-]*\s+"  # one word between the denial and the pair ("in-app")
NEG_BEFORE = re.compile(rf"(?<![\w'’])(?:(?:no|{NEG})\s+|pas\s+de\s+|pas\s+d['’])(?:{WORD}){{0,3}}$", re.I)
# before a plan word first, "no" denies only with a word between ("No hay plan Premium"); right
# before it, it is Portuguese "in the" ("Disponível no plano Pro")
NEG_BEFORE_PLAN_FIRST = re.compile(rf"(?<![\w'’])(?:(?:{NEG})\s+(?:{WORD}){{0,3}}|no\s+(?:{WORD}){{1,3}}"
                                   rf"|pas\s+de\s+(?:{WORD}){{0,3}}|pas\s+d['’](?:{WORD}){{0,3}})$", re.I)
CLAUSE_END = re.compile(r"[.,;:!?()\[\]|]|\s[-\u2013\u2014]\s")


def plan_word(w):
    w = w.lower()
    return w in PLAN_WORD or w[-1:] in ("s", "n") and w[:-1] in PLAN_WORD or w[-2:] == "en" and w[:-2] in PLAN_WORD


def denied(line, start, plan_first=False):
    before = line[max(0, start - 120): start]
    return bool((NEG_BEFORE_PLAN_FIRST if plan_first else NEG_BEFORE).search(CLAUSE_END.split(before)[-1]))


def tier_claims(line):
    """(start, end) of each plan-name claim in the copy of an app that sells nothing."""
    out = set()
    for m in TIER.finditer(line):
        tier, word = m.group(1), m.group(2)
        if tier[0].isupper() and (plan_word(word) or tier.lower() != "plus" and word[0].isupper()
                                  and word.lower() in TIER_PERIOD) and not denied(line, m.start(1)):
            out.add((m.start(1), m.end(2)))
    for m in PLAN_FIRST.finditer(line):
        if m.group(2)[0].isupper() and not denied(line, m.start(1), plan_first=True):
            out.add((m.start(1), m.end(2)))
    return sorted(out)


def fmt(ds):
    return ", ".join(str(d) for d in sorted(ds))


def sentences(line):
    """(start, sentence) of each sentence in the line."""
    pos = 0
    for part in re.split(r"(?<=[.!?])(\s+)", line):
        if part and not part.isspace():
            yield pos, part
        pos += len(part)


def check(where, line, facts_path, prices, other, trials, names, pre, found, free=False, allowed=()):
    errs = []

    def excused(start, end):
        """A hit inside one occurrence of an allowed phrase that is longer than the hit: the phrase
        is the sentence the check misread, not a word that happens to sit near a claim."""
        return any(m.start() <= start and m.end() >= end and m.end() - m.start() > end - start
                   for rx in allowed for m in rx.finditer(line))
    claimed = -1  # end of the sign the number before took from after it
    # prices
    for m in NUMBER.finditer(line):
        # a sign is at most 6 characters and one space away; a short window keeps long lines linear
        b = BEFORE.search(line[max(0, m.start(1) - 12): m.start(1)])
        a = AFTER.search(line[m.end(1): m.end(1) + 12])
        held = lambda x: x and (x.group(1) not in WORDLIKE or x.group(1) in prices or x.group(1) in other)
        b, a = (b if held(b) else None), (a if held(a) else None)
        if b and m.start(1) - len(b.group(0)) < claimed:
            b = None
        if a:
            pos = m.end(1) + len(a.group(0))
            nxt = NEXT_NUMBER.match(line, pos)
            if nxt and nxt.start(1) == pos and len(a.group(0)) > len(a.group(1)):
                a = None
            elif not b:
                claimed = pos
        sign = (b or a)
        if not sign:
            continue
        sign = sign.group(1)
        curs = SIGNS.get(sign) or SIGNS.get(sign.lower()) or ({sign} if sign in ISO else set())
        value = amount(m.group(1))
        quote = (line[m.start(1) - len(b.group(0)): m.end(1)] if b else line[m.start(1): m.end(1) + len(a.group(0))]).strip()[:40]
        found["prices"] += 1
        have = {c: prices.get(c, set()) | other.get(c, set()) for c in curs if c in prices or c in other}
        if any(value in v for v in have.values()):
            continue
        if not have and free:
            errs.append(f'{where}: "{quote}": {facts_path} sells nothing (no_plans_reason), and '
                        f'other_amounts has no {"/".join(sorted(curs))} amount')
            continue
        if not have:
            errs.append(f'{where}: "{quote}": {facts_path} has no price in {"/".join(sorted(curs))}')
            continue
        known = set().union(*have.values())
        hint = ""
        near = [d for d in known if d != value and int(d) == value]
        if near:
            hint = f"; {fmt(near)} written without its cents?"
        errs.append(f'{where}: "{quote}" is {value}, not a price in {facts_path} '
                    f'({"; ".join(f"{c}: {fmt(v)}" for c, v in sorted(have.items()))}){hint}')
    # trial lengths
    for at, sentence in sentences(line):
        trial = TRIAL.search(sentence) or TRY.search(sentence) and TRY_WITH.search(sentence)
        for m in DURATION.finditer(sentence):
            if not (trial or FREE_BEFORE.search(sentence, 0, m.start()) or FREE_AFTER.match(sentence, m.end())):
                continue
            days = int(m.group(1)) * DAY[m.group(2).lower()]
            found["trials"] += 1
            if days in trials or excused(at + m.start(), at + m.end()):
                continue
            found["claims"] += 1
            have = (f"has trial_days: {', '.join(map(str, sorted(trials)))}" if trials
                    else "sells nothing (no_plans_reason): no trial" if free else "has no plan with trial_days")
            errs.append(f'{where}: "{m.group(0)}" trial is {days} days; {facts_path} {have}')
    # plan names
    if pre:
        # the prefix with its case ("Pro", not "pro Monat"), the period word in any case
        rx = re.compile(r"(?<!\w)" + f"[{SPACES}]+".join(map(re.escape, pre))
                        + rf"[{SPACES}]+([^\W\d_][\w-]*)(?!\w)")
        lower = {n.lower() for n in names}
        hits = list(rx.finditer(line))
        if line == line.upper() != line.lower() and pre != [w.upper() for w in pre]:  # PRO MONTHLY
            hits += re.finditer(r"(?<!\w)" + f"[{SPACES}]+".join(re.escape(w.upper()) for w in pre)
                                + rf"[{SPACES}]+([^\W\d_][\w-]*)(?!\w)", line)
        for m in hits:
            if m.group(1).lower() not in PERIOD:
                continue
            found["names"] += 1
            said = " ".join(m.group(0).split())
            if said.lower() not in lower and not excused(m.start(), m.end()):
                found["claims"] += 1
                errs.append(f'{where}: "{said}" is not a plan name in {facts_path} ({"; ".join(names)})')
    if free:
        for a, b in tier_claims(line):
            found["names"] += 1
            if excused(a, b):
                continue
            found["claims"] += 1
            errs.append(f'{where}: "{" ".join(line[a:b].split())}" reads as a plan name; '
                        f'{facts_path} sells nothing (no_plans_reason)')
    return errs


def main(argv):
    facts_path, files = "store/facts.json", []
    it = iter(argv)
    for a in it:
        if a == "--facts":
            facts_path = next(it, None) or die("--facts needs a file")
        elif a in ("-h", "--help"):
            print(__doc__)
            return 0
        elif a.startswith("-"):
            die(f"unknown option {a}")
        else:
            files.append(a)
    if not files:
        die("usage: check_prices.py [--facts store/facts.json] FILE...  (the store texts or built pages to check)")
    try:
        open(facts_path, "rb").close()
    except OSError:
        die(f"no {facts_path}: prices, plan names and trial lengths come from it, never from memory. "
            "Create it (git-workflow references/price-check.md) with each price read in the purchase "
            "dashboard or the store console, and name where in its \"confirmed\" line; or pass --facts; an app "
            "that sells nothing: \"plans\": [] and a no_plans_reason sentence (price-check.md)")
    conf, prices, other, trials, names, free, allowed = load_facts(facts_path)
    pre = product(names)
    errs, found = [], {"prices": 0, "trials": 0, "names": 0, "claims": 0}
    for f in files:
        for where, line in units(f, nfc(read(f))):
            errs += check(where, line, facts_path, prices, other, trials, names, pre, found, free, allowed)
    if errs:
        print(f"check_prices: {len(errs)} quote(s) do not match {facts_path} (confirmed {conf})")
        for e in errs:
            print(f"  {e}")
        print("Fix the copy, never the facts file to fit it: a price, trial or currency goes in there only after "
              "it is read in the purchase dashboard or the store console, with a new confirmed line. An amount "
              "that is no plan price (an intro offer, a price band in the app's content, a third-party price the "
              "app shows) goes in other_amounts.")
        if found["claims"]:
            print("A true sentence the check reads as a plan name or trial (a denial, another product's plan) goes "
                  "in allowed_phrases, the sentence or its distinctive part (price-check.md); prices never do.")
        return 1
    print(f"ok: {found['prices']} price(s), {found['trials']} trial length(s), {found['names']} plan name(s) "
          f"in {len(files)} file(s) match {facts_path} (confirmed {conf}{'; sells nothing' if free else ''})")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
