# Surface design rules

Every Surface screen, on the web pages and in the Android, iPhone and Mac apps, must pass these rules. They are written so each one can be checked on a real screen. If a change cannot meet a rule, say so in the pull request and explain why.

The rules come in three parts: how Marie (the AI) behaves in the interface, the usability numbers, and how conflicts between rules are settled.

## 1. AI rules

### Delegation Law
Riders hand whole tasks to Marie. Design the handoff.

- Before Marie starts a task, the screen shows the goal she understood, in one sentence.
- Her limits are visible: what she will not do without asking (spend money, contact anyone, post anything, change a saved route).
- When she finishes, the result is shown for review, not just announced.
- Applies to route planning, maintenance logging and reading notifications.

### Glass Box Rule
Every action Marie takes can be explained and reversed.

- Each action adds an entry to "What Marie did": what she did, why, and when.
- Each entry has an Undo button that works in one tap.
- An action that cannot be undone (calling the emergency contact, posting a hazard report) asks for confirmation first. It never runs and then apologises.
- An entry never shows the text of a phone notification, only that one was read.

### Generative UI Principle
Screens assemble themselves for the rider from a fixed set of parts.

- The app chooses which cards appear and in what order, by context: parked, riding, service due, first use.
- It only uses the cards and parts defined in the shared stylesheet. No one-off layouts.
- The main controls (bottom bar, Marie button, End ride) never move and never disappear.

### Agent-Readable Experience
AI agents use Surface too.

- Every control is a real `button`, `a`, `input` or has the correct ARIA role.
- Every control has a name a screen reader or agent can read (`aria-label` when there is no visible text).
- Ids that scripts, tests or agents depend on are stable. Renaming one is a breaking change.
- Developers reach rider data through the MCP connection, never by scraping pages. It is off until the rider creates a developer key.

### Calm Intelligence Constraint
More AI must not mean more noise.

- Marie speaks unprompted only for safety, or for something the rider asked her to watch.
- While riding: one short sentence at a time. Alerts never stack; a newer one replaces an older one.
- Everything else waits in a quiet list the rider opens when they choose.
- No badge counts, no pulsing, no sound for anything that is not urgent.

### Consent-First Memory
The rider owns what Marie remembers.

- "What Marie knows" is its own screen, one tap from Marie's page.
- Each memory is a plain sentence, with the reason and date it was saved.
- Each memory can be edited and deleted there. "Forget everything" is on the same screen.
- When Marie saves something new, she says so at that moment.

### Multimodal Default
One intent, any way of expressing it.

- Every main action works by voice, by tap and by typed text.
- All three give the same result and the same confirmation wording.
- A voice action always leaves something on screen; a tapped action can always be confirmed by voice.

### Human Signature Law
Surface should feel made by people.

- One set of icons, drawn for Surface, in one style.
- One typeface, served from Surface's own server, with an open licence.
- Wording is written and edited by a person: short, plain, no filler. With no working sensor, say "nothing is watching", never "the road is clear".
- Two moments get extra craft: starting a ride, and the end-of-ride summary.

## 2. Usability numbers

| Law | Rule |
|---|---|
| Fitts's Law | Tap targets are at least 48px in both directions. In riding mode, 64px, at the bottom edge within thumb reach. At least 8px between targets. |
| Hick's Law | One main action per screen. At most 3 choices on a riding screen. |
| Doherty Threshold | A tap shows a response within 100 ms, and a result or visible progress within 400 ms. |
| Miller's Law | Lists, menus and option groups hold 7 items or fewer before grouping or "Show more". |
| Jakob's Law | Use the patterns riders know: bottom bar, bottom sheets, back gesture, map controls where maps apps put them. |
| Postel's Law | Accept loose input (any phrasing, date format, miles or kilometres). Show one tidy format back. |
| Tesler's Law | The app carries the complexity. Offer a setting only where the choice is real; otherwise pick a good default. |
| Goal-Gradient Effect | Show progress toward the end: setup steps, distance left on a route, time to next service. |
| Zeigarnik Effect | Unfinished things (bike not set up, service overdue, ride not saved) stay visible in one place, quietly. |
| Peak-End Rule | A ride ends on a summary worth looking at. Errors end with what to do next. |
| Serial Position Effect | The most-used destinations sit first and last in the bottom bar. |
| Common Region, Proximity, Similarity | One card style. Related things share one card. Things that do the same job look the same on every page. |
| Law of Prägnanz | Simple shapes, one idea per icon, no decoration that carries no meaning. |
| Aesthetic-Usability Effect | Looks are not allowed to hide a problem: every number in this table is checked, not judged by eye. |

### Sizes and colour

- Text is never smaller than 14px. Body text is 16px. In riding mode the smallest text is 20px.
- Text contrast is at least 4.5:1 against its background (3:1 for text of 24px, or bold from 19px). In riding mode, 7:1 (4.5:1 for that larger text).
- Spacing uses only these steps: 4, 8, 12, 16, 24, 32px.
- Colours, type sizes, radii and shadows come only from the tokens in the shared stylesheet. No hex colours in a page.
- Every token has a dark and a light value. The app follows the phone's setting unless the rider chooses Light or Dark. Both themes pass every number above.
- Motion is short (under 250 ms) and is removed when the phone asks for reduced motion.
- Every focusable control has a visible focus ring.

## 3. When rules conflict

1. **Safety while riding beats everything.** If a rule would add reading or tapping on the bike, the riding numbers win.
2. **Generative UI against Jakob's Law:** the app chooses which cards appear, never where the main controls are.
3. **One-tap undo against reality:** what cannot be undone gets a confirmation before, not an undo after.
4. **Agent-Readable against privacy:** agents get structure, not secrets. The MCP connection never exposes phone notifications, live location, emergency-contact actions or another rider's data.
5. **Calm against Zeigarnik:** unfinished things are shown, never announced.

## 4. Checking

Run `node --experimental-websocket tools/design-check.mjs http://127.0.0.1:8787 /marie/` (add the other page paths) against a local server before any UI change is proposed. It loads each page in both themes and fails on a tap target under 48px, text under 14px, or contrast under 4.5:1.
