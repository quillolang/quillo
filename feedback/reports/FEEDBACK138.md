# Two GitHub issues: lazy components that answer 404, and what llms.txt tells an AI

| | |
|---|---|
| App | None: [issue 24](https://github.com/quillolang/quillo/issues/24) and [issue 25](https://github.com/quillolang/quillo/issues/25), both opened on 2026-12-13, taken up at the user's request, 2026-12-21 |
| Quillo | 0.9.8 (767ec1ec). Issue 24 was reported on 0.9.1 (1110d0c) and is the same there |
| Model | Claude Opus 5.5 |
| Tested with | Small programs under `quillo run`, each file a page names asked for over HTTP; every operator at the start of a line; `llms.txt` as the website has it |
| Q-range | Q-2265 to Q-2284 is this report's block. It uses Q-2265 to Q-2269 |

Both issues are right, and both are wider than they say:

- **Issue 24 is not about `meta`.** A view's or function's parameter breaks the page when it has a
  default and one of about 150 names that Quillo's browser code uses for itself. `order`, `live`,
  `link` and `display` are among them (Q-2265).
- **Even where nothing is missing, such a name costs the page about 70 KB** that it would share with
  the site's other pages (Q-2266).
- **Issue 25's list of line starts lacks six operators, not four**, and two of them depend on a space
  (Q-2267). The headings with internal notes come from comments in the source (Q-2268).

**Built at the user's request on the branch `feedback136`**, beside FEEDBACK136: Q-2265 to Q-2269. The
question under Q-2268 is decided.

## New issues

### Q-2265. A parameter such as `order = null` makes every lazily loaded component of the page answer 404

| Kind | Detected by | Attempts |
|---|---|---|
| silent | issue 24, in a browser; here by asking for each file | 3 |

```quillo
view Head(title, order = null) {
  <h2>{title} {order ?? "none"}</h2>
}

component Shell() {
  state tab = 0
  <main>
    <Head title="Orders" order="newest"/>
    <button onclick={() => tab = tab + 1}>next</button>
    {if tab == 1 { <Report/> }}       // over 2 KB of code, so loaded when first shown
  </main>
}
```

| Parameter of `Head` | The page's bundle | `Report`'s file |
|---|---|---|
| `label = null` | 1.6 KB | 200 |
| `order = null` | 76 KB | **404** |
| `meta = null`, `link = null`, `live = null`, `display = null` | 75 KB | **404** |
| `meta`, with no default | 1.8 KB | 200 |

A press on "next" shows nothing. `quillo check` and the server's log say nothing. Under `--watch` it
works, because nothing is split there.

Two things go wrong, one after the other (`src/client.rs`):

1. The page's bundle normally takes Quillo's runtime from a file all pages share. It cannot where the
   program assigns to a name of the runtime. The test for that looks for `order =` in the text, and a
   parameter's default is written just so. The parameter is the view's own and touches nothing.
2. The bundle then carries its own runtime. This path drops the lazy components' files but keeps the
   code that asks for them by address.

A function's default does it too (`fn says(order = 1)`). A component's own property, a `state` and a
`let` given a new value do not.

| Impact | |
|---|---|
| **Functionality** | Every component loaded later is missing from the page, whichever one has the name |
| **User** | Parts of a page never appear; the developer sees it work under `--watch` and fail in production |
| **Requests** | `/_quillo/c/HASH.js` answers 404 each time |
| **Security** | No change |

**Recommendation:** Fix the second step first: a bundle that carries its own runtime names no lazy file,
so nothing can be missing whatever led there. The page then loads everything at once, larger but
whole. Then Q-2266, so that this is rare. The trade-off is none for a page that works today. No decision
is needed.

**Built.** In Chrome, a press on "next" shows the component, where 0.9.8 shows nothing and reports
"Failed to fetch dynamically imported module". With each of the runtime's variables as the parameter, 37
names gave a 404 on 0.9.8 and none does now.

### Q-2266. The same names make a page carry its own copy of the runtime

| Kind | Detected by | Attempts |
|---|---|---|
| perf, silent | measuring Q-2265 | 1 |

With Q-2265's second step fixed, the page above is right but large: its bundle is 76 KB in place of
1.6 KB, and every page with such a view downloads its own copy.

Quillo's runtime has 93 functions and 62 constants with short lower-case names. A program's code cannot
assign to those: the name in it is always the program's own. Only the runtime's variables, 77 of them,
could be meant, and none is an everyday word (`removing` and `flushing` come closest).

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | Pages load more slowly, with no hint why |
| **Requests** | About 75 KB more for each different page bundle, before compression |
| **Security** | No change |

**Recommendation:** Ask whether the name is assigned only for the runtime's variables (`let`). The
trade-off is that this rests on the runtime's functions staying functions, so a test should hold it: a
view with each of those names as a parameter with a default. No decision is needed.

**Built**, with that test. A page with `order = null` has a bundle under 4 KB again. A parameter named as
one of the variables still makes the page carry its own runtime, and works.

### Q-2267. The docs' list of what continues a line leaves out six operators

| Kind | Detected by | Attempts |
|---|---|---|
| docs | issue 25 | 1 |

`llms.txt`, the user guide and the book say a line starting with `|`, `.method`, `&&`, `||`, `??`, `?`,
`:` or `else` continues the one before. Tried on 0.9.8, after `let a = 10`:

| The next line | Result |
|---|---|
| `+ 2`, `- 2`, `* 2`, `% 2`, `== 2`, `!= 2` | continues |
| `-2`, with no space | a statement of its own: `a` stays 10 |
| `+2`, with no space | an error |
| `/ 2`, `< 2`, `> 2`, `<= 2`, `>= 2` | an error, ``expected an expression, found `/` `` |

The one to know is `-`: `- 2` gives 8, and `-2` gives 10 and says nothing.

| Impact | |
|---|---|
| **Functionality** | No change: the documents are wrong, not the language |
| **User** | An AI or a person avoids a common style, or does not expect `- x` to join the line above |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** Say the whole list, the space after `+` and `-`, and the five that do not continue, in
all three places. A test runs each one, so that the list and the language stay together. The trade-off is
two more lines in a file read whole. Letting `/`, `<` and `>` continue too is not proposed: `<` starts
markup. No decision is needed.

**Built** in all three places, with that test. `llms.txt` changes on the website at the next release.

### Q-2268. Notes for Quillo's developers are published as headings in llms.txt

| Kind | Detected by | Attempts |
|---|---|---|
| docs | issue 25 | 1 |

`book/llms.py` makes a heading of every comment in the table of builtins (`src/builtin_docs.rs`). Five
are notes, not headings:

```text
### What it takes of text, as it takes it (FEEDBACK79.md, Q-1253; branch feedback72-81).
### Once `ask` with three arguments (FEEDBACK56.md, the user's decision 2026-11-09; branch
### feedback56).
```

They do harm past the noise: the builtins after a note are listed under it. `about` and `confirm`
stand under "feedback56)." and not under "Components".

`llms-full.txt` also holds the book's chapters, where 84 lines name a report or an issue, as in
"(FEEDBACK52.md, Q-679)". The issue does not ask about those, and the website's readers see them too.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | An AI reads words that mean nothing to it, and finds builtins under the wrong heading |
| **Requests** | No change |
| **Security** | No change: the reports are public |

**Recommendation:** `llms.py` takes a comment as a heading only where it names no report, and refuses to
write a file with one in a heading. The notes stay in the source, where the project's rules want them.

**Built** in `llms.py`.

**Decided: yes** (the user, 2026-12-21): the book loses its report names too. They told a reader nothing,
and the changelog keeps the history. **Built:** 84 lines of ten chapters, 85 of `USERGUIDE.md`, which
they are made from, and 3 of the README. Only the references went; "since 0.9.4" and every explanation
stayed. A test refuses a new one in the guide, the README, `llms.md` or a chapter, so a fix's comment
with its report's name goes in the code and the changelog.

### Q-2269. The guide says there are no lazy components, and there are

| Kind | Detected by | Attempts |
|---|---|---|
| docs | issue 24 | 1 |

The guide and the book say "no lazy component: an `App` whose `match` shows thirty pages carries the
thirty in its bundle". Since a page's bundle is split, a component the page does not show at first, with
over 2 KB of code of its own, is a file loaded when it is first shown.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | The requests under `/_quillo/c/` are a surprise, as they were to the person who reported Q-2265 |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** Say what is split, when and from what size, and that `--watch` splits nothing. No
trade-off, and no decision needed.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| A repro with `meta` in the lazy components too | The issue says they use it | The page carried everything and nothing was missing: the name must be in what the page shows first | 1 rewrite |
| `{if x => <b/>}` in markup | Taken from `for x in xs => ...` | parse error, which says what to write | 1 check |

## Limitations

- The app of issue 24 is private and was not tried.

## Edge cases checked that behave well

| Case | Result |
|---|---|
| A component's property, a `state` or a `let` named `order` | the bundle shares the runtime, and the lazy files are there |
| The same program with `label` | the same |
| `and`, `or`, `&`, `^`, `**` at the start of a line | an error that says what to write |

## Suggested order

| # | Step | Issue | Done when |
|---|---|---|---|
| 1 | No lazy address in a bundle with its own runtime | Q-2265 | every address a bundle names answers 200, with each of the names |
| 2 | Only the runtime's variables count as assigned | Q-2266 | a view with `order = null` shares the runtime |
| 3 | The documents and `llms.py` | Q-2267, Q-2268, Q-2269 | a test runs each line start; no heading names a report |

Repro: [Q-2265](../repros/Q-2265-a-parameter-default-named-as-the-runtime-loses-lazy-components/).
