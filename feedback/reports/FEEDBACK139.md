# An outside pull request, and what it still does better: unknown type names

| | |
|---|---|
| App | None: a review of [pull request 15](https://github.com/quillolang/quillo/pull/15) by CoconutTheSlayer, opened on 2026-11-26, at the user's request, 2026-12-23 |
| Quillo | 0.9.10 (b722d464) against the pull request (ad6cb263) |
| Model | Claude Opus 5.6 |
| Tested with | The same small programs under both; `check_program` and `quillo check` on 1,500 to 9,000 types; the pull request's own tests on its base |
| Q-range | Q-2285 to Q-2299 is this report's block. It uses Q-2285 to Q-2290 |

The pull request makes `quillo check` refuse a type no `type` declares (`u: Usr`). `main` has had that
since 0.8.24 (FEEDBACK108, Q-1600), written separately a week after the pull request was opened. So it
is not merged, and it conflicts with `main` in three files. It does six things better than `main` does.
The user asked for all six, on the branch `feedback139`.

What stays as `main` has it: the longer message, which says where a type can come from.

## Seen again

| ID | Where it bit | Attempts |
|---|---|---|
| Q-1120 | The limit on "did you mean" was never given to types (Q-2285) | 1 |
| Q-519 | Seven builtin types got the small-letter hint, not the other seven (Q-2286) | 1 |

## New issues

### Q-2285. Each unknown type is compared with every type of the program, past the check's limit

| Kind | Detected by | Attempts |
|---|---|---|
| perf, security | the pull request's own test, then timing `check_program` | 2 |

"Did you mean" for other names stops once a check has measured enough (Q-1120). Types, in annotations and
in patterns, never had that limit, and each wrong one also copied the list of all types.

**Measured:** `check_program` on n types and n names near them, both built alike. Its limit is 2 s.

| n | 1,500 | 3,000 | 6,000 | 9,000 |
|---|---|---|---|---|
| 0.9.10 | 0.20 s | 0.79 s | 4.05 s | 8.08 s |
| Branch `feedback139` | 0.01 s | 0.03 s | 0.06 s | 0.06 s |

From 6,000 on, 0.9.10 then gave up: its one error said that the code is too complex. The branch names all
9,000. A correct program costs the same to check: +0.03% instructions on the website, -0.07% on 6,000 types.

| Impact | |
|---|---|
| **Functionality** | Past the limit an unknown type is still an error, with no suggestion |
| **User** | No change in a program of ordinary size |
| **Requests** | A route that checks a visitor's code answers in its time |
| **Security** | A visitor's program could hold a check for several times its 2 s |

**Recommendation:** The same limit for types. Trade-off: a very large broken program gets its last
errors without a suggestion.

### Q-2289. A view's or a function's name passes as a type

| Kind | Detected by | Attempts |
|---|---|---|
| silent | reading the pull request beside `main`, then running it | 2 |

```quillo
view Card() = <div/>
fn show(c: Card) = c
print(show(1))      // quillo check: ok
```

The check asked whether the name is any name of the program's. No value is a `Card`: five kinds of value
were tried, and each call failed. `match x { Card => ... }` passed too, and never matched. The run always
treated `Card` as a type that is not there.

| Impact | |
|---|---|
| **Functionality** | `quillo check` and `quillo run` refuse such a program, and say where `Card` is defined |
| **User** | A program that only ever gave null to a `c: Card?` ran before and is refused now |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** An error, as for any type that is not there. Trade-off: the program in the User row
must now write `any`.

### Q-2286. `Date`, `Response`, `Decimal` and others are not told the builtin's name

| Kind | Detected by | Attempts |
|---|---|---|
| loud | the pull request's list beside `main`'s | 1 |

`Int` is told `int`. `Date`, `Response`, `Dec`, `Num`, `Money`, `Html`, `Fn`, `Vec`, `Decimal` and `Number`
were not. In a program with a `type Later`, `Date` was told "did you mean `Later`?".

| Impact | |
|---|---|
| **Functionality** | Every builtin type is covered, from the parser's own list; a program's own `type Date` still wins |
| **User** | The error names the fix |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** One list for annotations and patterns.

### Q-2287. A type that differs in its capitals only is not suggested

| Kind | Detected by | Attempts |
|---|---|---|
| loud | the pull request's test | 1 |

`Orderline` where the type is `OrderLine` had no suggestion, as the comparison ignores capitals and passes
over a name that is then equal.

| Impact | |
|---|---|
| **Functionality** | Such a name is looked for first, letters other than ASCII too (`UsÉr` for `Usér`) |
| **User** | The error names the fix |
| **Requests** | No change |
| **Security** | No change: it counts against the limit of Q-2285 |

**Recommendation:** Look for it first.

### Q-2288. A type whose own line was refused is refused again

| Kind | Detected by | Attempts |
|---|---|---|
| loud | the pull request's test | 1 |

An import that failed, a file that does not parse and a `type` inside a function each have their error.
The type's uses then got a second one, "there is no type `Missing`", which points away from the line to
mend. Other names have been spared this since Q-523.

| Impact | |
|---|---|
| **Functionality** | One error in place of several |
| **User** | The line to mend is the only one named |
| **Requests** | No change |
| **Security** | No change: the program is refused either way |

**Recommendation:** Treat a type as any other name.

### Q-2290. The guide says that the check does not find an unknown type

| Kind | Detected by | Attempts |
|---|---|---|
| docs | the pull request's change to the guide | 1 |

"What it does not find" still began with "an unknown type name in an annotation". It has been found since
0.8.24, and another passage of the guide says so.

| Impact | |
|---|---|
| **Functionality** | No change |
| **User** | The guide and the book agree with the check |
| **Requests** | No change |
| **Security** | No change |

**Recommendation:** Drop the sentence.

## What the change says on programs that exist

`quillo check` of both builds was compared on 12,290 programs: those written in Quillo's tests, the component
kit, the plugins, the website, the samples and the examples. 6,111 pass on 0.9.10 and the same 6,111 pass on the
branch. 17 of the others say something else: each lost a second error about a name whose import had failed
(Q-2288), and kept the first.

## Where the AI struggled

| What I wrote first | Why | What happened | Cost |
|---|---|---|---|
| `check_program(text)` | It reads as if it took a program | It takes a file's name, so the first timing measured an error | 1 run |

## Edge cases checked that behave well

| Case | Result |
|---|---|
| A type used before its line, taken `as` another name, or a program's own `type Date` or `type Int` | No error |
| A name in a file whose sibling's import failed | Still an error in its own file |
| 64 letters, and 65, in a confined check | Suggested, and not |
