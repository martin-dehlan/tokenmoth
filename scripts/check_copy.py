#!/usr/bin/env python3
# skills@d82f16f (managed by skills/sync.sh, edit it there)
# Copy check: the AI-writing tells in public English copy. Rules for its use:
# git-workflow, references/copy-check.md.
#
# Vendored from SlopMonster, tools/deslop.py, pinned at commit 3fc9787d9337
# (3fc9787d9337b57c599a80afbefbbb3be5a8eb0b):
#   https://github.com/ItsssssJack/SlopMonster/blob/3fc9787d9337b57c599a80afbefbbb3be5a8eb0b/tools/deslop.py
# The logic is upstream's. Local changes, each marked "LOCAL" where it is made:
#   1. --allow-file FILE: names listed there (app, feature or brand names that hold a catalogue
#      word) only remove their own catalogue words from the vocabulary count where the name
#      occurs, case-sensitively; every other rule scores the original text. A term must hold a
#      catalogue word, each word of that must hold a capital letter, and a term the proof rule
#      reads is refused, each with its line
#   2. --section NAME: Markdown only, score just the sections whose heading (any level) contains
#      NAME, without that heading line (one English section of a file with a section per locale);
#      an empty or blank NAME, no matching heading and a section without copy fail
#   3. flags without a file or text print the usage, and --view without an id a message, instead
#      of an IndexError traceback
#   4. the usage lines below name the script by its file name here and list 1 and 2
#   5. input that starts with a UTF-16 byte order mark or holds a NUL byte is refused (PowerShell
#      5.1 writes UTF-16 with `>` and Out-File, which read as UTF-8 scores 5/5 on anything)
# To update: fetch tools/deslop.py at the new commit, re-apply the LOCAL blocks, bump the commit
# above, run tests/check_copy_test.sh.
#
# MIT License
#
# Copyright (c) 2026 Jack Roberts
#
# Permission is hereby granted, free of charge, to any person obtaining a copy
# of this software and associated documentation files (the "Software"), to deal
# in the Software without restriction, including without limitation the rights
# to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
# copies of the Software, and to permit persons to whom the Software is
# furnished to do so, subject to the following conditions:
#
# The above copyright notice and this permission notice shall be included in all
# copies or substantial portions of the Software.
#
# THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
# IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
# FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
# AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
# LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
# OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
# SOFTWARE.
"""Hunt AI tells in the visible copy of a built page. Regex, no opinions, exits red.

    python3 check_copy.py index.html
    python3 check_copy.py index.html --view view-site     # score one tab only
    python3 check_copy.py --text "some copy to check"
    python3 check_copy.py notes.md --section English      # local: one Markdown section
    python3 check_copy.py page.html --allow-file .copy-allow   # local: skip listed names' catalogue words
    flags: --markdown, --allow-proof (proof hits print but cost no point)

This reads only what a visitor can SEE: it strips <script>, <style>, and every HTML
tag, so it scores the words on the page rather than the markup around them.

Scoring is out of 5. Below 5 exits non-zero. That is deliberate — "mostly clean"
copy is how a page ends up sounding like every other AI page on the internet.
"""
import html as _html   # aliased: `visible_text` takes a parameter named `html`
import re
import sys

# ── the catalogue ────────────────────────────────────────────────────────────
# Grouped by why they are a tell, because the fix differs per group.

# Matched by root, so every inflection fires: `elevate` also catches elevates,
# elevated, elevating, elevation. Landing-page copy is written in the third
# person ("Acme elevates your workflow"), so exact-string matching missed the
# single most common surface form of every word here.
VOCAB = [
    'delve', 'leverage', 'seamless', 'elevate', 'robust', 'unlock', 'unleash',
    'empower', 'streamline', 'cutting-edge', 'state-of-the-art', 'game-changer',
    'game-changing', 'revolutionize', 'revolutionise', 'transformative',
    'transformation', 'innovate', 'holistic', 'synergy', 'synergies', 'paradigm', 'bespoke',
    'meticulous', 'tapestry', 'testament', 'beacon', 'unparalleled', 'supercharge',
    'turbocharge', 'effortless', 'next-level',
    # second tier: fine once in a long page, damning in every section
    'pivotal', 'foster', 'showcase', 'compelling', 'intuitive', 'world-class',
    'best-in-class',
]

# Words with an ordinary literal sense — "we craft furniture", "harness the
# horse", "the landscape of the valley". Matched exactly, never by root, so the
# innocent use survives and only the marketing inflection is caught.
VOCAB_EXACT = [
    'crafted', 'curated', 'harnessing', 'harness the power', 'journey', 'realm', 'landscape',
    'navigate the', 'in the world of', "in today's", 'ever-evolving', 'fast-paced',
    'look no further', 'dive in', "let's dive", 'deep dive', 'embark',
    'unlock the power', 'buckle up', 'the secret sauce', 'level up',
]


def _root_pattern(word):
    """A regex matching `word` and its inflections.

    Strip a trailing e/ed/ing/ly to get the root, then allow the suffixes back.
    The bare `e?` alternative is load-bearing: without it, stripping the `e` from
    `elevate` leaves `elevat`, which no longer matches the base form itself.
    """
    root = re.sub(r'(ed|ing|ly|e)$', '', word)
    if len(root) < 4:                     # too short to stem safely
        return rf"(?<!\w){re.escape(word)}(?!\w)"
    return rf"(?<!\w){re.escape(root)}(?:e|es|ed|ing|ion|ions|ional|ive|al|ally|s|ly|ness)?(?!\w)"

# Negated "just/only/merely/simply", in either register.
#
# `\bnot\b` cannot match inside `isn't` — there is no standalone `not` token there — so
# an uncontracted-only pattern misses every contracted form, which is the register a
# model reaches for when it is trying hardest to sound human. Matching the `n't` suffix
# covers isn't / aren't / wasn't / doesn't / don't / won't / can't without enumerating
# them. Straight and curly apostrophes both.
_NEG_JUST = r"(?:\bnot|n['’]t)\s+(?:just|only|merely|simply)\b"

# The Y clause of the swap, reached across a comma or a single full stop. It is not
# always a copula — "it doesn't just park you, it GETS you there" is the same move — so
# this takes a pronoun subject and lets any verb follow. The punctuation carries the
# precision: "It's not just about money." has no Y clause and stays clean, and so does
# "Do not just take my word for it."
_XY_TAIL = r"[^!?]{0,80}?[,.]\s*(?:it|this|that|they|we|you|he|she|i)\b"

PHRASES = [
    # constructions, not words — these are the loudest tells
    # The contracted and uncontracted forms both matter: formal register is not an
    # adversarial rewrite, it is the default thing a model emits.
    (_NEG_JUST + r"[^.!?]{0,80}\bbut\b", "the 'not just X, but Y' construction"),
    (_NEG_JUST + _XY_TAIL, "the 'not just X, it's Y' construction"),
    (r"\bwhether you(?:'?re| are)\b[^.!?]{0,40}\bor\b", "the 'whether you're X or Y' opener"),
    (r"\bmore than just\b",                        "'more than just'"),
    (r"\b(that|this)(?:'?s| is) where\b[^.!?]{0,30}\bcomes? in\b", "'that's where X comes in'"),
    (r"\bsay goodbye to\b",                        "'say goodbye to'"),
    (r"\bimagine (a|an|the)\b",                    "the 'imagine a…' opener"),
    (r"\bin conclusion\b|\bto sum up\b",           "essay-summary phrasing"),
    (r"\bwhen it comes to\b",                      "'when it comes to' filler"),
    (r"\bat the end of the day\b",                 "'at the end of the day'"),
    (r"\bthe key is\b|\bthe truth is\b",           "throat-clearing opener"),
    (r"\bhelps? you to\b|\bcan help you\b",        "hedged benefit ('helps you to…')"),
    (r"\bmay potentially\b|\bcould potentially\b|\bmight possibly\b", "stacked hedging"),
    (r"\bvery unique\b|\bquite literally\b",       "intensifier padding"),
    # Openers and self-answering questions. Cheap literals, near-zero false
    # positives, and they cover the register a pure vocabulary list cannot see.
    (r"\bhere'?s the thing\b|\blet'?s break (it|this) down\b|\bthe best part\b",
                                                   "throat-clearing opener"),
    (r"\bready to get started\b|\blet'?s get started\b", "boilerplate CTA"),
    (r"\bthe (result|answer|catch|kicker|upshot)\?\s", "self-answering question"),
]

# Invented social proof. Deliberately broad: this is the one mistake with no
# route back, so recall matters more than precision. If your number is real and
# you can evidence it, pass --allow-proof and the rule drops to advisory.
# Hyphenated compound modifiers. One is ordinary English: "a 25-year warranty".
# Four in a sentence is a model reaching for authority it has not earned, and the
# giveaway is that they stack in front of one noun: "our industry-leading,
# context-aware, best-in-class, AI-powered platform". The floor is high on purpose.
# Real trade copy runs one to three per hundred words, and stacked slop runs sixty.
COMPOUND = re.compile(r'\b[a-z]{2,}-[a-z]{2,}(?:-[a-z]{2,})*\b', re.I)
COMPOUND_FLOOR = 4

PROOF = re.compile(
    # Digits, thousands separators and a decimal point, but never a trailing
    # full stop. Absorbing it let "Don't Make Me Think, 2000. The reader…" read
    # as a proof claim, because the year swallowed the sentence break and then
    # reached across it for a noun. A number and its noun live in one sentence.
    r"([\d][\d,]*(?:\.\d+)?)\s*\+?\s*"
    r"((?:happy|early|active|satisfied|verified|trusted|delighted)\s+)?"
    r"(?:\w+\s+){0,1}"
    r"(users?|customers?|learners?|students?|teams?|members?|companies|businesses"
    r"|homeowners?|subscribers?|clients?|patients?|readers?|sites?|projects?)"
    # Closed with a word boundary, like `_root_pattern`. Without it `sites?`
    # matched inside "sitemaps", `teams?` inside "teamsters" and `projects?`
    # inside "projectors", and "12 sitemaps" scored as invented social proof.
    r"(?!\w)",
    re.I)


def normalise(t):
    """Fold the typographic variants back to the plain ones the rules match.

    A non-breaking hyphen is not `-`, \xa0 is not a space, and a curly
    apostrophe is not `'`. Miss any of them and `cutting-edge`,
    `it's not just X` and `whether you're` all stop matching on real copy,
    because real copy is exactly where the pretty characters come from.

    Every input path runs through here. Markdown skipped it once, and the
    construction rules went blind on every .md file with a smart quote in it.
    """
    t = t.replace('‑', '-').replace('\xa0', ' ').replace('’', "'")
    return re.sub(r'\s+', ' ', t).strip()


def visible_text(html):
    """What a visitor actually reads. Script/style stripped, tags removed."""
    t = re.sub(r'<(script|style)\b.*?</\1>', ' ', html, flags=re.S | re.I)
    t = re.sub(r'<!--.*?-->', ' ', t, flags=re.S)
    t = re.sub(r'<[^>]+>', ' ', t)
    # Decode every entity, not a hand-written six. Numeric entities used to leak
    # through as literal text: each `&#x27;` donated a phantom semicolon to the
    # punctuation rule, and every apostrophe-encoded page went blind to the
    # `it's not just X` and `whether you're` patterns.
    t = _html.unescape(t)
    return normalise(t)


def read_utf8(path):
    """Read a file as UTF-8, whatever the machine's locale says.

    open() with no encoding= uses the locale's, which is cp1252 on a stock
    Windows install. A UTF-8 page then decodes its em-dashes and curly
    apostrophes into mojibake, .replace('\u2019', "'") never fires, and
    window.count('\u2014') counts zero. The punctuation and construction rules
    go silently blind: the same copy scores 4/5 through --text and 5/5 CLEAN
    from a file path, and the file path is what CI wires in.

    A gate that passes because it cannot read is worse than no gate at all.
    Reported by @Azrael259 in #3, who hit it on Windows.
    """
    return open(path, encoding='utf-8', errors='replace').read()


def markdown_prose(md):
    """The prose of a Markdown file, with the specimens removed.

    A literal is not copy. A README that documents `delve` has not shipped the
    word, it has quoted it, and a linter that cannot tell the difference makes
    every catalogue score zero. So four things come out before scoring:

      fenced blocks   ```…```      commands and code, never prose
      inline code     `delve`      the specimen being named
      struck text     ~~before~~   the line being shown as wrong, on purpose
      images          ![alt](src)  alt text is metadata, not body copy

    Link text stays, because that is read as part of the sentence. Everything
    else is scored exactly as before: this strips markup, it does not soften a
    single rule.
    """
    md = re.sub(r'```.*?```', ' ', md, flags=re.S)
    md = re.sub(r'!\[[^\]]*\]\([^)]*\)', ' . ', md)
    md = re.sub(r'\[([^\]]*)\]\([^)]*\)', r'\1', md)
    # Stand-ins, not deletions. Removing `[needs number]` outright welds
    # "you do not have, write ... and move on" into a false rule-of-three, and
    # a linter that invents a hit is worse than one that misses. Two letters
    # keep the clause intact without ever matching a rule itself.
    md = re.sub(r'`[^`]*`', ' it ', md)
    md = re.sub(r'~~.*?~~', ' it ', md, flags=re.S)
    # Headings, table cells and rows are separate copy, not one long sentence.
    # Joined, two em-dashes from two table rows read as one machine cadence.
    md = re.sub(r'^\s{0,3}#{1,6}\s*(.*)$', r' . \1 . ', md, flags=re.M)
    md = re.sub(r'\|', ' . ', md)
    # A bullet is its own line of copy. Left joined, two list items donate one
    # em-dash each and read as a single machine cadence that nobody wrote.
    md = re.sub(r'^\s*(?:[-*+]|\d+\.)\s+', ' . ', md, flags=re.M)
    md = re.sub(r'^\s*>\s?', ' . ', md, flags=re.M)
    md = re.sub(r'[*_>]', ' ', md)
    return normalise(md)


# LOCAL (change 2): --section. A store-text source holds one `## Language (code)` section per
# locale, and the catalogue is English only, so only the English section is scored. A heading
# inside a fenced block is not a heading; a deeper heading stays in the section it belongs to.
# The matched heading line itself is left out, so a section with no body has nothing to score
# and fails like an empty file; a BOM in front of a first-line heading would hide it.
def markdown_section(md, name):
    out, keep, level, fence, matched = [], False, 0, False, 0
    for line in md.lstrip('\ufeff').splitlines():
        if re.match(r'^\s{0,3}```', line):
            fence = not fence
        m = None if fence else re.match(r'^\s{0,3}(#{1,6})\s+(.*)$', line)
        if m and not (keep and len(m.group(1)) > level):
            keep, level = name.lower() in m.group(2).lower(), len(m.group(1))
            matched += keep
            continue
        if keep:
            out.append(line)
    return '\n'.join(out), matched


def pick_section(md, name, where):
    md, matched = markdown_section(md, name)
    if not matched:
        sys.exit(f'deslop: no heading in {where} contains "{name}"')
    if not markdown_prose(md).split():
        sys.exit(f'deslop: section "{name}" in {where} has no copy')
    return md


# LOCAL (change 5): UTF-16 or NUL bytes. read_utf8 replaces what it cannot decode, so a UTF-16
# file reads as a NUL-interleaved string that no rule matches and scores 5/5 on slop.
def read_input(path):
    with open(path, 'rb') as f:
        raw = f.read()
    if raw.startswith((b'\xff\xfe', b'\xfe\xff')) or b'\x00' in raw:
        sys.exit(f'deslop: {path} is UTF-16 or holds NUL bytes, not UTF-8 text: save it as UTF-8 '
                 '(PowerShell 5.1: Set-Content -Encoding utf8, not > or Out-File)')
    return read_utf8(path)


# LOCAL (change 1): --allow-file. A product, feature or brand name can collide with the
# catalogue (an app called Journey, a tab called Level Up). Each listed term, one per line, `#`
# anywhere starts a comment, is a name: it holds at least one catalogue word, and every word of
# those catalogue words holds a capital letter (`iCloud Seamless`, `Let's Dive In`; not
# `Your journey`). The text is never changed: audit() scores it as written, and only its
# vocabulary hits are counted again by name_vocab(), which drops a hit when every word character
# of it lies inside the catalogue words of an occurrence of a listed name (matched
# case-sensitively, whole words). So a name in a list still makes a rule of three, a hyphenated
# name still counts in a compound stack, "Imagine The Secret Sauce" is still the opener, and
# "Let's Dive In" with `Dive In` listed still scores `let's dive`. A term cannot switch a rule
# off: `and`, `users`, `— a` or `just` hold no catalogue word and are refused, and "Journey"
# covers "Journey keeps notes" but not "your journey". A term the proof rule reads is refused
# too: that is what --allow-proof with a source is for.
def _low(s):
    # lower() turns the dotted capital I into two characters; spans index the original text
    return s.replace('\u0130', 'I').lower()


def _vocab_spans(low):
    spans = []
    for w in VOCAB:
        spans += [m.span() for m in re.finditer(_root_pattern(w), low)]
    for w in VOCAB_EXACT:
        spans += [m.span() for m in re.finditer(rf"(?<!\w){re.escape(w)}(?!\w)", low)]
    return spans


def read_allow_file(path):
    try:
        lines = read_input(path).splitlines()
    except (FileNotFoundError, IsADirectoryError, PermissionError) as e:
        sys.exit(f'deslop: cannot read {path}: {e.strerror}')
    terms = []
    for n, line in enumerate(lines, 1):
        t = normalise(line.split('#', 1)[0].lstrip('\ufeff'))
        if not t:
            continue
        spans = _vocab_spans(_low(t))
        lower = [w for a, b in spans for w in t[a:b].split() if not any(c.isupper() for c in w)]
        why = ('holds a number the proof rule reads: use --allow-proof, with its source in the report'
               if PROOF.search(t) else
               'nothing to allow: no word the check scores' if not spans else
               f'"{lower[0]}" is lower case: list the name as it is written' if lower
               else None)
        if why:
            sys.exit(f'deslop: {path}:{n}: "{t}": {why}')
        terms.append(t)
    return terms


def name_vocab(text, terms):
    """audit()'s vocabulary hits, without those that lie wholly inside a listed name's
    catalogue words. Only the vocabulary rule reads this."""
    # Match on audit()'s own string. lower() can lengthen a character (the dotted capital I),
    # so `at` maps a position in `text` to its position in `low`.
    low, covered = text.lower(), set()
    at = [0]
    for c in text:
        at.append(at[-1] + len(c.lower()))
    for t in terms:
        for m in re.finditer(rf"(?<!\w){re.escape(t)}(?!\w)", text):
            for a, b in _vocab_spans(_low(m.group(0))):
                covered.update(range(at[m.start() + a], at[m.start() + b]))
    hits = []
    pats = ([(w, _root_pattern(w)) for w in VOCAB]
            + [(w, rf"(?<!\w){re.escape(w)}(?!\w)") for w in VOCAB_EXACT])
    for w, pat in pats:
        n = sum(1 for m in re.finditer(pat, low)
                if not {i for i in range(*m.span()) if re.match(r'\w', low[i])} <= covered)
        if n:
            hits.append((w, n))
    return hits


def take_value(args, flag):
    """LOCAL: remove `flag VALUE` from args; returns (args, VALUE or None)."""
    if flag not in args:
        return args, None
    i = args.index(flag)
    if i + 1 >= len(args):
        sys.exit(f'deslop: {flag} needs a value')
    return args[:i] + args[i + 2:], args[i + 1]


def audit(text):
    hits = {'vocab': [], 'phrases': [], 'punctuation': [], 'rhythm': [], 'proof': []}
    low = text.lower()

    for w in VOCAB:
        n = len(re.findall(_root_pattern(w), low))
        if n:
            hits['vocab'].append((w, n))

    for w in VOCAB_EXACT:
        n = len(re.findall(rf"(?<!\w){re.escape(w)}(?!\w)", low))
        if n:
            hits['vocab'].append((w, n))

    for pat, label in PHRASES:
        found = re.findall(pat, low)
        if found:
            hits['phrases'].append((label, len(found)))

    # Em-dash density: two or more in one sentence reads as machine cadence.
    # Bounded to a 220-char window on purpose — UI strings (nav items, quiz options,
    # labels) carry no terminal punctuation, so a naive sentence split merges the
    # whole page into one "sentence" and this rule fires on every page. Ask me how
    # I know. A linter that cries wolf gets switched off.
    for s in re.split(r'(?<=[.!?])\s+', text):
        for i in range(0, max(1, len(s)), 220):
            window = s[i:i + 220]
            if window.count('—') >= 2:
                hits['punctuation'].append(('two or more em-dashes in one sentence',
                                            window[:70].strip()))
                break
    for s in re.split(r'(?<=[.!?])\s+', text):
        for i in range(0, max(1, len(s)), 220):
            window = s[i:i + 220]
            found = COMPOUND.findall(window)
            if len(found) >= COMPOUND_FLOOR:
                hits['punctuation'].append((f'{len(found)} hyphenated compounds stacked '
                                            'in one sentence', ', '.join(found[:4])))
                break

    # Floor of 3: two semicolons in a long technical page is a style, not a tell.
    if text.count(';') > max(3, len(text) // 1200):
        hits['punctuation'].append(('semicolon-heavy for web copy', f"{text.count(';')} found"))

    # Tricolon: the rule-of-three reflex. Two shapes, deliberately narrow.
    #
    # With the Oxford comma, three single words: "faster, smarter, and better".
    # Without it, the third item must be a 2–3 word phrase that ends the clause:
    # "Trusted, reliable and built to last". That phrase requirement is what
    # separates a rhetorical flourish from a plain list of services —
    # "Inspection, repair and replacement for homes and commercial buildings"
    # is three real things a roofer does, its third item runs long, and
    # flagging it would be exactly the wolf-crying that gets a linter switched
    # off. Note the shape is what is judged, not the meaning: a three-word
    # closing item ("replacement for homes") does fire, by design.
    for pat in (r'\b(\w{4,}),\s+(\w{4,}),\s+and\s+(\w{4,})\b',
                r'\b(\w{4,}),\s+(\w{4,})\s+and\s+((?:\w+\s+){1,2}\w+)\s*[.!?,;:]'):
        for m in re.finditer(pat, text):
            hits['rhythm'].append(('rule-of-three list', m.group(0)[:60]))

    for m in PROOF.finditer(text):
        hits['proof'].append(m.group(0).strip())

    return hits


def report(hits, label='', allow_proof=False):
    weights = {'vocab': 1, 'phrases': 1, 'punctuation': 1, 'rhythm': 1, 'proof': 1}
    if allow_proof:
        # The one rule a regex cannot judge: it sees a number beside a noun, not
        # whether you can evidence it. --allow-proof still prints the hits, but
        # stops a true, defensible claim from blocking a green build forever.
        weights['proof'] = 0
    failed = [k for k, v in hits.items() if v]
    score = 5 - sum(weights[k] for k in failed)
    score = max(0, score)

    titles = {
        'vocab': 'AI vocabulary',
        'phrases': 'AI constructions',
        'punctuation': 'punctuation cadence',
        'rhythm': 'rule-of-three rhythm',
        'proof': 'possible invented proof',
    }

    if label:
        print(f'── {label}')
    for k in ('proof', 'phrases', 'vocab', 'punctuation', 'rhythm'):
        if not hits[k]:
            continue
        print(f'  {titles[k]}:')
        for item in hits[k][:8]:
            print(f'    · {item[0] if isinstance(item, tuple) else item}'
                  + (f'  ({item[1]})' if isinstance(item, tuple) and len(item) > 1 else ''))
        if len(hits[k]) > 8:
            print(f'    · …and {len(hits[k]) - 8} more')

    print(f'\n  score {score}/5', end='  ')
    print('CLEAN' if score == 5 else 'needs a cleanse')
    return score


if __name__ == '__main__':
    # Reading UTF-8 correctly means real non-ASCII now reaches print(), and a
    # Windows console is cp1252: one CJK character or emoji inside a flagged
    # snippet would end the run in a UnicodeEncodeError traceback. Replace
    # rather than raise. Naming the tell is the job; echoing it byte-for-byte
    # is not, and the suite already asserts this tool never shows a traceback.
    try:
        sys.stdout.reconfigure(errors='replace')
    except (AttributeError, ValueError):      # already-wrapped or exotic stream
        pass

    args = sys.argv[1:]
    if not args:
        sys.exit(__doc__)

    allow_proof = '--allow-proof' in args
    args = [a for a in args if a != '--allow-proof']

    as_md = '--markdown' in args
    args = [a for a in args if a != '--markdown']

    # LOCAL (changes 1-3): the value flags, and no IndexError when only flags were given.
    args, allow_file = take_value(args, '--allow-file')
    args, section = take_value(args, '--section')
    args, vid = take_value(args, '--view')
    if not args:
        sys.exit(__doc__)
    if section is not None and not section.strip():
        sys.exit('deslop: --section needs a name, e.g. --section English')
    if section is not None and not (as_md or args[0].endswith('.md')):
        sys.exit('deslop: --section works on Markdown only (a .md file, or --markdown)')

    if args[0] == '--text':
        text = ' '.join(args[1:])
        if as_md:
            if section is not None:                       # LOCAL (change 2)
                text = pick_section(text, section, '--text')
            text = markdown_prose(text)
    elif args[0].endswith('.md') or as_md:
        try:
            md = read_input(args[0])                      # LOCAL (change 5)
        except (FileNotFoundError, IsADirectoryError, PermissionError) as e:
            sys.exit(f'deslop: cannot read {args[0]}: {e.strerror}')
        if section is not None:                           # LOCAL (change 2)
            md = pick_section(md, section, args[0])
        text = markdown_prose(md)
    else:
        try:
            html = read_input(args[0])                    # LOCAL (change 5)
        except (FileNotFoundError, IsADirectoryError, PermissionError) as e:
            sys.exit(f'deslop: cannot read {args[0]}: {e.strerror}')
        if vid is not None:                               # LOCAL (change 3): via take_value
            # score one element only: slice from its id= to the next id="view-…"
            start = html.find(f'id="{vid}"')
            if start < 0:
                sys.exit(f'no element with id "{vid}"')
            nxt = html.find('id="view-', start + 1)
            html = html[start:nxt if nxt > 0 else len(html)]
        text = visible_text(html)

    terms = read_allow_file(allow_file) if allow_file is not None else []   # LOCAL (change 1)

    # Nothing to score is a failure, not a pass. A cleanse that times out leaves a
    # zero-byte file, and a gate that stamps an empty file CLEAN reports slop as
    # clean at exactly the moment the pipeline broke.
    if not text.split():
        sys.exit('deslop: no visible copy to score — empty input')

    print(f'{len(text.split())} words of visible copy\n')
    hits = audit(text)
    if terms:                                             # LOCAL (change 1)
        hits['vocab'] = name_vocab(text, terms)
    sys.exit(0 if report(hits, allow_proof=allow_proof) == 5 else 1)
