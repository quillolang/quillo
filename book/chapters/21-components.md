# Components

A `component` is a view with state that also runs in the browser:

```quillo
component Counter(start: int = 0) {
    state count = start                  // state: set once; assigning it updates what shows it
    let double = count * 2               // recomputed on every render
    <div>
        <span>{count} (x2 = {double})</span>
        <button onclick={() => { count += 1 }}>+</button>
    </div>
}

route GET / = <html><body><Counter start={5}/></body></html>
```

- The server renders it like a view, inside a `<quillo-island>` that carries its props
  and state. The page loads its bundle automatically, and the browser resumes the
  component from that state, on the server's own elements (see below). The island is
  `display: contents`, so it does not change the layout, but it is still an element:
  a child selector such as `.posts > li` does not reach the component's root element
  (write `.posts li`, or give the component's root the class), and `:first-child` or
  `:nth-child` count the islands, so each component in a list is a "first child" of its
  own island. A component whose root
  is a table's or a select's part (`tr`, `td`, `th`, `thead`, `tbody`, `tfoot`,
  `caption`, `colgroup`, `option`, `optgroup`) has no island element, since the browser
  would move it out of the table: its root element carries the island (`data-qi`), so a
  row component is a row; the island's attributes on it are the server's, and those the
  markup writes of their names are left out. Inside an `<svg>`, which draws no
  `<quillo-island>`, a component whose root is one element (`<rect>`, `<g>`, `<a>`, an
  inner `<svg>`) is its own island the same way, from the server and when the browser
  makes it, a deferred one too; outside an `<svg>`, and in a `<foreignObject>`, it is in
  its island as before. `raw(...)` in a component is likewise in a
  `<quillo-raw style="display: contents">`, which a child selector does not see through.

  ```quillo
  component Row(name: str, qty: int) {
      <tr><td>{name}</td><td>{qty}</td></tr>
  }

  view Stock() = <table><tbody>
      <Row name="lamp" qty={2}/>
      <Row name="desk" qty={1}/>
  </tbody></table>
  ```

  Each row is `<tr data-qi="" data-c="Row" ...>` in the page, with no island around it,
  so `tbody > tr` finds both.

  A component inside another whose root is not one element (several rows, a list of them,
  a branch, nothing), where only table or select parts may stand or inside an `<svg>`, is
  written between two comments, which the HTML parser leaves in place: `<!--q
  data-c="Rows" ...-->` and `<!--/q-->`, the component around it saying `data-qm`. The
  browser takes it up as written and removes the comments, so what was typed before the
  code came stays. Placed straight in a route's page, such a
  component is taken up only when its root is one element; otherwise the browser makes it
  again as the page loads. In the browser, a component made inside a table part, a
  `<select>`, an `<optgroup>`, a `<datalist>` or an `<svg>` has no island element either:
  one root element is its own island and several go in as they are, so a row component
  whose root is a branch is a row, and a branched `<svg>` component is drawn.

  Rows written straight into a `<table>`, with no `<tbody>`, are taken up too, and so are a
  `<thead>` before them, a `<tfoot>` after them, bare `<col>`s and a component that wraps a
  row component. The HTML parser puts such rows in a `<tbody>` of its own, which
  the page keeps; a table the browser makes has none, so write the `<tbody>` when a
  selector must find it either way. A list whose items mix `<tbody>` or `<thead>` items
  with `<tr>` rows is made again, with its component, as the page loads.
- `state count = start` declares state, set once (`~count = start` is the short form).
  After that it is just `count`, and assigning to it (`count += 1`) updates what reads
  it, and nothing else. A component's code runs once. A `let` that reads state or props
  (`let double = count * 2`) is worked out again when they change. So is a statement
  that reads them (`if running { every(...) }`). An assignment written alone in the body,
  `count = len(items)`, runs once, as the component starts, and does not follow what it
  reads: `quillo check` warns of one that reads a prop or another state (`` `count = ...`
  runs once, as <T> starts: it does not follow `items` when that changes; for a value that
  follows it, write `let count = ...` in place of the state ``), so a value worked out
  from others is a `let`. Each place in the
  markup that shows a value follows only that value: changing one row's text changes that
  text. Assigning the value a state already has does nothing. A `state` is declared at the
  top of the component's body, not inside an `if`, `for`, `while`, `fn` or block: the error
  says to declare it there, with a first value, and set it where it was
  (`` `state` goes at the top of a component's body, not inside an `if`: declare `state n =
  0` there and set it in the `if` ``).

  ```quillo
  component Total(price: int) {
      ~qty = 1                                  // the same as `state qty = 1`
      let total = price * qty                   // worked out again when qty changes
      <p>{qty} x {price} = {total} <button onclick={() => { qty += 1 }}>+</button></p>
  }
  ```

  `<Total price={3}/>` shows `1 x 3 = 3`, and `2 x 3 = 6` after a click.
- `for` in markup keeps a row for each item: by its `key={...}`, else by its place. The
  key is the row's element's, written after `=>` or as the value of a block
  (`for p in xs { let n = p.name; <li key={n}>{n}</li> }`, whose statements the key may use).
  `key` is the list's, not passed to the view or component, so neither may take a
  parameter named `key` (a load-time error); an attribute written twice on one element
  is an error too.
  A row that is a choice (`? :`, `if`/`else`, `match`) is keyed by its branches' `key`s.
  A branch that shows nothing needs none (an `if` with no `else`, `null`, `false`, `true`,
  `{ }`, `cond && <li key=...>`), and the row is keyed by the others, so an `if` that
  filters the list (`for x in xs { if x.on { <li key={x.id}>...</li> } }`) keeps each row's
  typing and focus through a reorder. With a branch that shows something and has
  no `key`, the rows are kept by place. A `key` that reads other state
  (`` key={`${ver}:${x.id}`} ``) makes its rows again when that state changes, as a `key`
  outside a loop does.
  A row whose item changed is updated where it shows what changed, and moved rows keep
  their DOM, focus, the selection in a field and the scroll of what scrolls in them, a
  row of several elements too (in browsers without `Element.moveBefore`, Safari, the
  focus, selection and scroll are put back after the move, and a frame in a moved row
  loads again).
  `if`, `? :`, `match` and `cond && <markup>` in markup make a
  branch again only when another one is chosen: an input in one keeps its focus and
  what was typed while the page updates. Nested components keep their own state.

  ```quillo
  component Todos() {
      state items = [{ id: 1, text: "milk" }, { id: 2, text: "bread" }]
      <div>
          <ul>{for it in items => <li key={it.id}><input/> {it.text}</li>}</ul>
          <button onclick={() => { items = reverse(items) }}>Reverse</button>
      </div>
  }
  ```

  Type in the first row's input and press Reverse: "bread" comes first, and what you
  typed moves with "milk", as its row was moved, not written again.
- `@event={fn}` handles DOM events (`@click`, `@input`, `@scroll`, `@submit`, ...), on
  HTML elements only (on a view or component tag it is an error). `onclick={fn}` is the same
  handler, written as HTML and JSX write it, and the form this guide's examples use
  (`onsubmit`, `oninput`, `onmount`, ...); on a view or component, `on_change={...}` or
  `onChange={...}` is a parameter like any other. There are no
  modifiers: `@click.prevent` is taken as an event named `click.prevent`, which never
  fires, and `quillo check` says so; call `e.preventDefault()`. Event names are not checked, so a misspelt one
  (`@clik`) is silent. Clicks are handled once, at the document, innermost first, so
  `e.stopPropagation()` stops outer handlers, and a library that stops a click before
  it reaches the document hides it from Quillo; other events listen on their element.
  An element Quillo takes off the page runs no handler as it goes: an input that its own
  Enter handler hides hears no `blur` from leaving (Chrome sent one, and an inline edit
  saved twice), while what comes later, such as a dropped card's `dragend`, still reaches
  its handler.
  The function may take the event `e` (it gets it only if it declares a parameter):
  - `e.value` and `e.checked` of the input (`null` and `false` when it has none), `e.key`
    of a key press, `e.type`;
  - `e.form`: the fields of the form, as a map (a file field gives the file's name; a
    name given twice, the last), with the name and value of the button that sent it,
    as the browser sends them;
  - `e.target`: the element itself;
  - any other field of the browser's event (`e.clientX`, `e.deltaY`, `e.shiftKey`,
    ...), then of the element (`e.scrollTop`, `e.scrollHeight`, `e.clientHeight`,
    `e.dataset`, ...);
  - its methods: `e.preventDefault()` keeps the browser from doing what it would (an
    arrow key moving the cursor, a pasted image going into a textarea). It must come
    before anything the handler waits for (a `server fn`), since by then the browser
    has gone on.

  ```quillo
  component Search() {
      state sent = ""
      <form onsubmit={(e) => { sent = e.form.q }}>
          <input name="q" onkeydown={(e) => { if e.key == "Escape" { e.value = "" } }}/>
          <button>Go</button>
          <p>{sent}</p>
      </form>
  }
  ```

  Submitting shows what was typed and the page stays; Escape empties the input.

  Setting a field sets the element's, when the event has no field of that name:
  `e.value = ""` empties the input (a file picker too, so that picking the same file
  again fires `change`). `@submit` does not reload the page. HTML5 drag and drop
  (`e.dataTransfer`), pointer capture (`e.target.setPointerCapture(e.pointerId)`) and
  SVG markup work as they do in the browser.
- What a person changes in the page is two-way by itself *(since 0.7)*: `<input value={name}/>`, where
  `name` is the component's state and nothing on the input sets it, keeps the input and
  `name` in step, typing included. The same for each thing a person can change:

  | Element | Attribute | Changed by the person on |
  |---|---|---|
  | `<input>` (text, number, date, range, color, ...), `<textarea>`, `<select>` | `value` | `input` |
  | `<input type="checkbox">` | `checked`, `indeterminate` | `change` |
  | `<details>` | `open` | `toggle` |
  | `<dialog>` | `open` | `close` |
  | `<video>`, `<audio>` | `muted`, `volume` | `volumechange` |
  | `<video>`, `<audio>` | `currentTime` | `timeupdate` |
  | `<video>`, `<audio>` | `playbackRate` | `ratechange` |

  ```quillo
  component Settings() {
      state name = ""
      state notify = true
      state more = false
      state loud = 0.8
      <form>
          <input value={name}/>
          <input type="checkbox" checked={notify}/>
          <details open={more}><summary>More</summary>...</details>
          <audio src="/bell.mp3" volume={loud}></audio>
          <p>{name}, {notify ? "notified" : "quiet"}, volume {loud}</p>
      </form>
  }
  ```

  A form's reset (a `<button type="reset">`, or `form.reset()`) sets each bound field's
  state from the field again, so `name` above empties with its input; a reset the page
  prevents changes nothing.

  A number or range input gives a number back (`null` when empty, or only spaces), so
  `qty + 1` after typing 3 is 4, and text being typed that already reads as the state's
  number is left as typed (`1.0`, `2.50`, `1e3` are not rewritten to `1`, `2.5`, `1000`).
  A text input, `<textarea>` or `<select>` bound to a state that holds a number gives a
  number when the text is that number's own form, and text otherwise (`"02"` stays text),
  `null` when empty; bound to a text state it gives text. A range's value is set again
  when its `min`, `max` or `step` change, so a value set with a new `max` is kept, and one
  past the new limits is brought into them, as the browser does. A player's `volume` is
  kept between 0 and 1 and its `playbackRate`
  between 1/16 and 16, whatever the state says, and a place the player has just reported
  is not sought back to while it plays.

  It stays one way, the attribute held to the value, when:
  - the element has a handler of its own on an event that says it changed (`@input` or
    `@change` for a value, `@change` or `@click` for a box, `@toggle` or `@close` for
    `open`, the player's own events): a transform, `value={code} @input={(e) => { code =
    upper(e.target.value) }}`, or a check before the value is taken;
  - it is `readonly` (but not `readonly={false}`);
  - the value is not a state (a `let`, a prop, an expression): an input showing a `let`
    keeps what is typed and sets nothing;
  - what the element is cannot be known when the program is compiled: a `type={...}`
    decided as it runs, or a `{...spread}` (which may hold a handler);
  - it is a radio (unticking one fires no event, so each cannot follow a state of its
    own: give the group one state and `checked={size == "s"}`), or a `<select multiple>`,
    whose `value={list}` marks each option the list names, on the server and in the
    browser.

  A `<select value={x}>` is written on the server as `selected` on the first option `x`
  names (by its `value`, else by its text, spaces collapsed), or none, which shows the
  first; the select itself gets no `value` attribute, which HTML does not have. In the
  browser the value is set once its options are in, and again when they change, so
  options made from a list that arrives later still show the one `x` names; what a person
  picked is kept while the page updates, unless options are added or taken away. Options
  that are components count the same: one made anew sets the select back to `x`.

  `quillo check` warns of an input whose value is a parameter (a view's, or a component's
  prop) or a state's field (`value={form.name}`) when nothing on it takes what is typed: no
  handler, no `bind:`, no `name=` for a form sent to a route, not `readonly` or `disabled`.
  The input would show the typed text while the program kept what it had: "typing here
  changes nothing: `v` is `Field`'s parameter, which `value=` only shows". Pass the state's
  own input down, give the field a state of its own, or take what changes with `@input`.

  `value` on a checkbox, radio, file or button input is not what a person changes, and
  stays an attribute.
- `bind:x={y}` says the same in so many words, for any attribute in the table, and also
  binds a local variable, and works with a handler of its own: `bind:value` with `@input`
  is one listener, the binding first, so the handler reads the state already set:
  `<input bind:value={amount} @input={refresh}/>`. `y` is the component's state or a
  local, not a global or a map's field (give each input its own state, and make the map
  with a `let`). On a custom element (`<my-field>`), `bind:value` and `bind:checked` listen
  to `input` and `change`. Any other `bind:` is an error that names those there are.
- An input with `value={x}` (or `checked`, `selected`, and a `<video>`'s or `<audio>`'s
  `muted`) that is one way is held to `x`: after each handler it is set back to the state,
  so typing the state does not take is undone. A bare `<input>` keeps what is typed, read
  through `e.value` or `e.form`.

  ```quillo
  component Pin() {
      state pin = ""
      <input value={pin} oninput={(e) => { if len(e.value) <= 4 { pin = e.value } }}/>
  }
  ```

  The handler takes four characters; a fifth is typed, not taken, and undone, so the
  input still shows `1234`.

  A field that its handler rewrites as it is typed (capitals, a refused key, a card or
  phone mask, a trim) keeps the caret in the text that did not change: in what comes
  before the change it keeps its place, in what comes after it keeps its distance from
  the end, and in the part that changed it goes after the new text. While a
  person composes with an input method (Japanese, Chinese, an accent from a dead key),
  the field is not written: the program's value goes in when the composition ends, and a
  field the program did not set meanwhile keeps what was composed. A field that loses the
  focus is written at once.
- `style={...}` takes text or a map of properties *(since 0.7)*: `style={{ color: tone, font_size:
  "2rem", marginTop: "3px", "--gap": "4px" }}`, where `_` and camelCase are written as
  `-` (`font-size`, `margin-top`), a custom property is kept as it is, and a `null` or
  `false` value is left out; the same on the server and in the browser. A number is in
  pixels, as React has it, except `0` and React's unitless properties (`opacity`,
  `z-index`, `line-height`, `flex`, `font-weight`, `order`...) and custom properties:
  `{ fontSize: 12, opacity: 0.5, "--gap": 4 }` is `font-size: 12px; opacity: 0.5; --gap: 4`
  *(since 0.7: `12` was written bare, and the browser dropped it)*. `ms` starts a prefix as
  `Webkit` and `Moz` do: `msFlex` is `-ms-flex`. A value's `{`, `}`, `;` and `\` are
  written as CSS's escapes (`\7b `, `\7d `, `\3b `, `\5c `), so a value from data is one value
  and adds no declaration: `{ color: "red;background:url(//evil)" }` is one colour the
  browser does not take. A key is a property's name (letters, digits, `-` and `_`) or a
  custom property's; another key is left out *(since 0.7)*.
- `class={...}` takes text, a map (the keys whose values are true) or a list (its texts,
  lists inside it flattened, `null`, `false`, `true` and `""` skipped, a map in it giving
  its true keys), as `clsx` does: `class={{ active: on, off: !on }}`, `class={["card", big
  && "big"]}` *(since 0.7: they were written as Quillo text)*. Quillo's truthiness counts,
  so `{ d: 0 }` gives `d`. Nothing left gives no `class` at all. After an update the
  element has exactly the new classes.
  `style={...}` and `class={...}` change only what they name when what they read
  changes: a `transform` or a class a handler set by hand stays, so a drag does not jump
  home. `<details open={x}>` and `<dialog open={x}>` follow `x` when `x` changes, and
  leave what a person opened or closed alone otherwise.

  ```quillo
  component Badge(tone: str, big: bool) {
      <p style={{ color: tone, font_size: "2rem", margin_top: big ? "1rem" : null, "--gap": "4px" }}>New</p>
  }
  ```

  `<Badge tone="teal" big={false}/>` writes `style="color: teal; font-size: 2rem; --gap:
  4px"`: `margin-top` is left out.
- `==` on two of the page's objects (elements, events) asks whether they are the same one.

  ```quillo
  component Modal() {
      state open = true
      state backdrop = null
      <div class="backdrop" onmount={(el) => { backdrop = el }}
           onclick={(e) => { if e.target == backdrop { open = false } }}>
          {open && <div class="box">Click outside to close</div>}
      </div>
  }
  ```

  A click on the box reaches the backdrop's handler too, with the box as `e.target`, so
  only a click on the backdrop itself closes it. (`e.currentTarget` is the document, as
  clicks are handled there.)
- Assigning state updates the page a moment later (once the handler's synchronous code
  is done, or at its first wait), all changes at once. A state is changed when it gets a
  different value: assigning the same list again does nothing, and assigning an equal
  but new list updates what reads it. Code that sets what it reads goes round in a loop,
  and is stopped after 1,000 rounds with a message in the console. See
  [Reactivity](#reactivity) for the whole model.

  ```quillo
  component Pair() {
      state a = 0
      state b = 0
      <button onclick={() => { a += 1; b = a * 10 }}>{a} and {b}</button>
  }
  ```

  A click shows `1 and 10` at once; the page never shows `1 and 0` in between.
- `every(ms, f)` in a component's code calls `f` every `ms` milliseconds, in the browser,
  for as long as the code that called it stands: `if running { every(100, step) }`
  runs a game while `running` is true, starts again with the new speed when that changes,
  and stops when `running` is false or the component leaves the page. On the server it
  does nothing. It is called from the component's code (or a `let` or `if` there), from an
  `@mount`, or from one of its event handlers, before or after a wait: one a handler
  starts runs until the component leaves the page, even once the row or branch that held
  the button has gone (see [Whose a timer is](#whose-a-timer-is)). A tab in the background
  is slowed by the browser to once a second at most.
  A tick that finds that timer's last run still waiting does nothing, so a poll slower
  than its timer runs one call at a time and shows each answer; a run with no answer
  after 30 seconds (or two gaps, if that is longer) is given up on, and the next tick
  starts anew. A clock's tick should not share an `every` with a call that waits: give
  it its own. The time may be of any length, as `run_after`'s may: a browser's own timer
  takes one over 2,147,483,647 ms (24.8 days) as none, and so did both before 0.9.6.

  ```quillo
  component Stopwatch() {
      state running = false
      state tenths = 0
      if running { every(100, () => { tenths += 1 }) }
      <p>{tenths / 10} s <button onclick={() => { running = !running }}>{running ? "Stop" : "Start"}</button></p>
  }
  ```

  Start counts in tenths of a second; Stop ends the `every`, as the `if` that called it no
  longer stands.
- `run_after(ms, f)` *(since 0.7)* calls `f` once, `ms` milliseconds on, unless what it
  belongs to has gone first: from a handler, its component; otherwise the component, row
  or branch whose code started it (see [Whose a timer is](#whose-a-timer-is)). There is no
  `setTimeout`; a debounce or a throttle is an `every` under a state flag that the tick
  turns off. `page_updated()` *(since 0.7)* in a handler waits until the page shows what the handler
  has set so far, to read or focus what that made appear.
  `listen(url, f)` follows a stream the same way (see [Streaming](#streaming)), and opens
  it again when the connection drops (after a second, doubling up to 30 s), not when the
  stream ends.

  ```quillo
  component Save() {
      state saved = false
      <p>
          <button onclick={() => { saved = true; run_after(2000, () => { saved = false }) }}>Save</button>
          {saved && <span>Saved</span>}
      </p>
  }

  component Names() {
      state names = ["Ana"]
      <div>
          {for n in names => <input class="name" value={n}/>}
          <button onclick={() => {
              names = names + [""]
              page_updated()                    // the new input is in the page now
              js("document.querySelector", ".name:last-of-type").focus()
          }}>Add</button>
      </div>
  }
  ```

  "Saved" shows for two seconds. Add puts a new input in the page and focuses it, which it
  could not do before `page_updated()`, as the input was not there yet. In a component's
  own statement nothing waits for it, and `quillo check` says so *(since 0.9.6)*: write
  `run_after(0, () => { ... })` around what needs the page.
- Component code, and the functions, views and constants it uses, is compiled to
  JavaScript. Code that cannot run in a browser is an error when the program loads
  (under [`--watch`](#options-of-quillo-run), the option for working on a program, `quillo run main.qwe --watch`: in the log right after the load, and in the browser's console of
  a page that needs the component; and in `quillo check`, for what the component calls
  directly): `request`, `db`, `env`
  (but for variables named `PUBLIC_...`), files, `reply`, or a global the server changes
  (pass it as a prop instead). `http.*` runs in the browser, from event handlers (see
  [What the browser can reach](#what-the-browser-can-reach)). Any name is fine in
  component code, JavaScript's own words included (`new`, `class`, `this`, `window`): the
  compiler renames them.

  ```quillo
  component Orders() {
      state rows = db.query("select * from orders")
      <p>{len(rows)} orders</p>
  }
  ```

  ```
  main.qwe:2: error: `db.query` is not available in the browser, where <Orders> also runs; use a `server fn`
  ```

  Ask the server for them instead: `server fn orders() -> list with db = db.query("select * from
  orders")`, then `state rows = orders()`.
- What the browser has of the standard library: text, lists, maps, numbers, errors,
  `raw`, `escape`, `url_encode`, `now`, `random`, `random_int`, `uuid`, `format_number`,
  `markdown` (made by the server), `highlight`, `t` and `locale`, `json`, `re`, `math`,
  `stats`, `vec`, `date`, `money`, `http.*`, and what only a page has: `url`,
  `navigate`, `every`, `listen`, `receive`, `ask`, `notify`, `js`, `js_new`,
  `channel.open`. `print` writes to the console. Not there, and an error when the
  program loads: `env` (but `PUBLIC_`), `sleep`, files, `redirect`, `respond`,
  sessions and cookies, `crypto`, `image`, `db`, `publish` and `watch`, tenants,
  uploads, `schedule`, `stream`, `events`, `http.stream`, `join_on`, services.

  ```quillo
  component Receipt(total: float, at: str) {
      state ref = uuid()                    // drawn once, on the server
      <p>{format_number(total)} on {at}, ref {ref}</p>
  }
  ```

  `<Receipt total={1234.5} at="2026-11-03"/>` shows `1,234.5 on 2026-11-03, ref` and a
  uuid, the same on the server and in the browser. `random()`, `random_int` and `uuid()`
  written in the body or the markup would be drawn again when the component wakes in the
  browser, and the page would change under the visitor (`quillo check` warns, in markup
  given with `return` too): a `state` keeps the server's, and a prop (`ref={order.ref}`)
  works too. `env("PUBLIC_SHOP")` may join them; `env("DB_URL")` may not.
- There is nothing built in for `document`, `window`, `localStorage`, the clipboard,
  focus or scrolling: reach them through the page, `js("localStorage.getItem", k)`,
  `js("navigator.clipboard.writeText", s)`, `js("window.innerWidth")` (no arguments
  reads a value), and `el.focus()` on an element (see [JavaScript
  libraries](#javascript-libraries)).

  ```quillo
  component Theme() {
      state dark = false
      <button onclick={() => {
          dark = !dark
          js("localStorage.setItem", "theme", dark ? "dark" : "light")
      }}>{dark ? "Dark" : "Light"}</button>
  }
  ```

  `js("document.querySelector", "#name").focus()` focuses an input the same way. A loop over
  what the page gives as a list reads its items *(since 0.9.6; before, index and element
  pairs)*: `for row in js("document.querySelectorAll", ".row") { row.classList.add("on") }`.
  While the server renders a component `js` gives null, so using what it gives in the
  component's own body, outside a handler, `@mount` or an `if` that asks for it, is an error
  in `quillo check` *(since 0.9.6: each request of the page was a 500)*.
- Each page loads two scripts, whose addresses change with their content, so the browser
  keeps them for good. Their comment lines, blank lines and indentation are taken out, but
  they are not minified: names and the spaces inside a line stay.
  - `/_quillo/r/<hash>.js`, the runtime: the parts of it the program's components
    reach (about 142 KB, 39 KB gzipped, for a page with one counter). Every page of the program
    loads the same one, so the browser downloads it once.
  - `/_quillo/b/<hash>.js`, the page's own code: the components it was rendered with,
    every component they can show, and what they use. Pages with the same components
    share it, whichever of them each showed.

  A page with no components loads no script. The server keeps the bundles of the last
  256 sets of components pages were made of (`quillo_bundles` under [`--metrics`](#options-of-quillo-run)); a
  page that names one no longer kept is sent the whole program's. A component
  the page can show and was not rendered with, with over 2 KB of code of its own, is left out of
  the bundle: it is a file too, `/_quillo/c/<hash>.js`, loaded when it is first shown. So an
  `App` whose `match` shows thirty pages loads the one it starts on, then each as it is opened.
  There is nothing to write for it. Under `--watch` a page loads one bundle instead, the runtime as
  it is written, which loads a file per component and function (see [Debugging](#in-the-browser)).

  ```sh
  curl -s localhost:8080/ | grep -o '/_quillo/[rb]/[^"]*'
  # /_quillo/r/f68b2dc51ad5ad52.js
  # /_quillo/b/0767fa4dd4c7b224.js
  ```
- And only when it is needed: the server's HTML shows at once, and the bundle comes
  when someone reaches for a component (points at, touches or focuses it, presses a key
  in it, or scrolls it, for one that handles `scroll`: that scroll is done again once the
  code is in). What they typed before it came is kept, and each click, double click,
  right or middle click, press and release is done again then as it was made: on the
  same element, at the same point, with the same buttons, keys and click count (a
  `@pointerdown` may still capture a pointer whose finger was lifted meanwhile). A
  click waits for the code, so a checkbox ticks and a link is followed then; should the
  code fail to load, they are done as the page alone does them. (The idea comes from
  Flickr, Google's JSAction, Angular's preboot and event replay, Qwik and React: see
  Acknowledgements in the [README](README.md#acknowledgements).) A
  component that runs by itself (`every`, `live`, `listen`, `channel.open`, `js`, `js_new`,
  `@mount` in its code or markup, or in a component nested inside it) or that is the page (in
  `<body>` itself, an app) loads as soon as the page is idle. `/_quillo/quillo.js` has
  every component, for pages that load it themselves. Text responses are gzipped for
  browsers that accept it.

  Of the components above, `Total` and `Todos` wait for a person to reach them;
  `Stopwatch` (an `every` in its code) and `Modal` (an `@mount`) load as soon as the page
  is idle.
- A component is an element `<quillo-island data-c="Name" data-p="{props}"
  data-s="{state}">`, with `data-l` and `data-v` for live state and `data-e` when it runs
  by itself. `data-s` is the state the server rendered it with, and is not written again
  as the state changes: after a click that makes `count` 6, it still says 5, so a test
  or a tool reads the page, not `data-s`. A component inside another is written with
  `data-p="{}"`, as the one around it passes its props when it runs; one made in the
  browser (`{open && <Detail/>}` after a click) carries `data-c` alone.
  Values cross as JSON, with these marked so they come back as they were: a
  decimal (`{"$dec": "12.50"}`), an int past 2^53 (`{"$int": "..."}`, a BigInt in the
  browser), an error value (`{"$quillo_err": ...}`); a whole float is written `2.0`, and
  read back as a float. NaN and infinities become `null`; dates are their text, as
  everywhere. A map whose one key starts with `$` is written `{"$": [key, value]}` and
  read back as that map, so a key a visitor chose (`set({}, k, v)`) cannot pass for one
  of these marks in another visitor's page or on the server, both ways: in a `server
  fn`'s arguments and answer, island state and props, live data, services and sessions.
  Nor can any text become a number in the JSON the browser writes (`?q=%00int:5` reached
  a `server fn` as the int 5).

  `<Counter start={5}/>` from the top of this section is sent as:

  ```html
  <quillo-island style="display:contents" data-c="Counter" data-p="{&quot;start&quot;:5}"
      data-s="{&quot;count&quot;:5}"><div>...</div></quillo-island>
  ```
- A `state` that still holds its very prop (`state items = initial`) is written in the
  page as a reference to the prop, not as a second copy of it.

  ```quillo
  component List(initial: list<str>) {
      state items = initial
      <ul>{for i in items => <li>{i}</li>}</ul>
  }
  ```

  `<List initial={["a", "b"]}/>` carries `data-p="{"initial":["a","b"]}"` and
  `data-s="{"items":{"$quillo_prop":"initial"}}"`: the list once.
- Components are resumed, not made again: the browser runs a component's code once,
  from the state the server sent, and takes the server's elements as its own (checking that
  they are the same) instead of replacing them, so images do not reload, a scrolled
  list stays where it is and what someone typed stays typed. Each component is resumed
  when it is first reached, the others when they are needed. An element whose tag or
  text differs (a script changed the page) is made again, for that component only. An
  attribute the markup sets that differs (changed, removed or added) is the browser's
  value: under `--watch` it is said (`where it wrote title="changed", the browser makes
  title="title"`) and the component is made again, and in production the value is put
  in place, so a browser extension that rewrites styles makes no component again.
  Classes a script adds, attributes the markup does not set, and a field's `value`,
  `checked` or `selected` (what a person typed or picked) are not compared. A CR in text
  is written `&#13;` and a NUL U+FFFD, on both sides, so a note typed in a `<textarea>`
  and posted with CRLF is taken up as written.
  `state` initializers do not run again in the browser: the server's values win. There
  is no virtual DOM: each state is a signal, tied to the text, attributes and classes
  that show it, and a list's rows are moved by key.

  ```quillo
  component Roll() {
      state seed = random_int(1, 1000000)       // drawn once, on the server
      <p>{seed}</p>
  }
  ```

  The browser shows the number the server drew, and keeps it: it does not draw again.
- A JavaScript error in a handler, `@mount`, a statement or an initializer is written
  to the console (`quillo: ...`), and pushed onto `window.__quilloErrors` if the page
  made that list; the component goes on. There is no error overlay on the page.

  ```quillo
  component Broken() {
      state n = 0
      <button onclick={() => { js("JSON.parse", "{"); n += 1 }}>{n}</button>
  }

  route GET / = <html>
      <head><script>window.__quilloErrors = []</script></head>
      <body><Broken/></body>
  </html>
  ```

  Each click stops at the bad JSON (so `n` stays 0), writes the error to the console, and
  adds it to `window.__quilloErrors`, where a test can read it; the button goes on
  answering.
- `ask(message, { title, ok, cancel, tone })` (a tool's question to the person at an AI
  client is `about(question, choices, default)`, refused in a component: see [Tools for AI
  clients](#tools-for-ai-clients)) asks in a dialog on the page and waits for
  the answer (`true` or `false`) — a handler goes on after it, and its buttons, unless
  `ok` and `cancel` are given, are in the page's locale (see
  [Translations](#translations)); `notify(message, { title,
  tone, seconds })` shows a note that goes by itself. Both are markup with `q-` classes
  in a host the page lays out (`<body data-notices="dialog-center toasts-top-right">`)
  and styles: keyboard, focus and screen readers are taken care of (Escape, the
  backdrop and Cancel answer `false`; `tone: "danger"` starts on Cancel; a note goes
  after 4 seconds unless `seconds` says otherwise). Both are in the browser's top layer
  (see [Layers](#layers)): the question is a modal `<dialog>` and the notes are a
  popover, so no `z-index` of the page's covers them, and they work from inside a modal of
  the page's own, where the notes are put so that they can be clicked. A `<div>` at a
  `z-index` was under both, and its OK took no click *(since 0.9.1)*.
  What the page gives no CSS gets a plain look: the question in a box at the centre of a
  dim, the notes in the corner the host's place names. Quillo's own rules for them weigh
  nothing (they are inside `:where()`), so any rule of the page's wins, with no
  `!important`. On the server both are an error:
  they speak to someone in the browser, on a page that is open. `quillo check` refuses them
  where the code surely runs on the server (a route, a `server fn`, a tick, a job, the top
  level, a page state's initializer), and says what reaches someone who is not on the page:
  `notification.send` sends to their devices (see [Notifications](#notifications)), and
  `publish` updates the pages that are open *(since 0.8.7: they passed the check, and every
  call was a 500)*. A plain function, which may run on either
  side, is not guessed: called on the server, it fails as it runs, saying the same.

  ```quillo
  component Remove(id: int) {
      state gone = false
      <button onclick={() => {
          if ask("Delete this order?", { title: "Delete", ok: "Delete", tone: "danger" }) {
              gone = true
              notify("Deleted", { tone: "success" })
          }
      }}>{gone ? "Deleted" : "Delete"}</button>
  }
  ```

  The dialog starts on Cancel, as its tone is `danger`; Delete answers `true`, and the
  note goes after 4 seconds.
- The classes and attributes Quillo sets itself, for a sheet to style. No `.qwe` file
  writes them, so a tool that drops CSS it finds no use for (PurgeCSS and the like) must
  be told to keep them:

  | Set by | Classes and attributes |
  |---|---|
  | `ask` | `q-notices` (the host), `q-backdrop` (the `<dialog>`, which covers the window), `q-dialog` (the box), `q-title`, `q-message`, `q-actions`, `q-cancel`, `q-ok`; `q-open` while shown; `q-plain` on a box the page gave no colour and no background |
  | `notify` | `q-notices`, `q-toasts` (the list, a popover), `q-toast`, `q-title`, `q-message`, `q-close`; `q-open` while shown; `q-plain` on a list the page placed nowhere, and on a note the page gave no colour and no background |
  | `ask`, `notify` with `tone` | `q-` and the tone, on the dialog or toast: `q-danger`, `q-success` |
  | the host's places | the page's `data-notices` on `<body>`, else `dialog-center toasts-top-right`, as classes of `q-notices` (any `dialog-...` and `toasts-...`). While a modal `<dialog>` of the page's is open, the notes are inside it, in a `q-notices` with the same classes, so a rule by place (`.q-notices.toasts-bottom-left .q-toasts`) holds there too; a rule by the host's id (`#q-notices`) does not. A page that places the host itself (`.q-notices { position: fixed; ... }`) and gives `.q-toasts` no side of its own keeps the list in the host's flow, as a `<div>`: it is then under an open modal, as before; give `.q-toasts` a side (`top`, `right`, `bottom` or `left`) to have it in the top layer |
  | `highlight(code, lang)` | `hl-k` keywords, `hl-s` strings, `hl-c` comments, `hl-n` numbers and constants, `hl-f` functions called, `hl-t` types and tags, `hl-a` attributes, properties and keys |
  | `<quillo-media>` | `data-state`: `connecting`, `waiting`, `playing`, `ended`, `unsupported`; one that sends: `starting`, `sending`, `refused`, `ended`, `unsupported` |
  | a component's `style` | `data-q-<id>` on the elements it writes |

  ```css
  .q-backdrop { background: rgb(0 0 0 / 40%); }
  .q-dialog { border-radius: 8px; padding: 1.5rem; }
  .q-dialog.q-danger .q-ok { background: crimson; color: white; }
  .q-toast.q-success { border-left: 4px solid seagreen; }
  ```
- In the browser a value is what it is on the server, or an error, never another value.
  A whole float keeps its type: `type_of(2.0)` is `float`, `2.0 / 0` is `inf`, an `int`
  parameter, an index or `range` refuses `2.0`, a `float` parameter or prop makes `2` the
  float it asks for *(since 0.9.4; it refused it)*, a
  record's `float` field widens an int, and a field bound to a float state gives floats.
  Ints past 2^53 are exact (BigInts) in arithmetic, comparisons, `math`, `stats`, `vec`,
  ranges and every builtin that takes an int, and past 64 bits they are the server's
  `integer overflow` (`math.factorial(20)` is exact, `math.factorial(21)` overflows on
  both sides); an int is never `-0`. Numbers cross between the server and the page as
  their JSON text, so a float stays a float both ways (state, props, a `server fn`'s
  arguments and answers); in a browser whose `JSON.parse` gives no number's text (Safari
  before 18.4, Firefox before 135), one pass over the text marks them first. The page's
  own JavaScript (`js(...)`, a library) gets plain numbers. Text in a component writes a
  whole float as `2`, on both sides, so the page the server sends is the one the browser
  would make and is taken up, not made again; elsewhere the server writes `2.0`. Text has
  no exponent; `json.stringify` writes `2.0` on both sides, and turns to an exponent where
  JavaScript does (`1e+21`, `1e-7`). `math.*` may differ in the last digits, as each side
  has its own library.

  ```quillo
  component Price() {
      let whole = 2.0
      <p>{whole} {7 / 2}</p>
  }
  ```

  Both sides show `2 3.5`.
- A map keeps its keys in the order they were set, on the server and in the browser,
  keys that look like whole numbers too (a JavaScript object puts those first, in number
  order): `keys`, `values`, `for [k, v] in m`, `str`, `json.stringify`, `url_encode`,
  `merge`, spreads, `+`, `group_by` and records read them alike on both sides, so a
  map of ids, years or prices shows in one order, and a signature or a cache key made
  from `json.stringify` is the same. JSON the browser reads (`json.parse`, an
  `http` answer's `json`, a `server fn`'s answer, island state and props, live data,
  channels, streams) keeps its keys in the order written. With `--watch`, a component the
  browser had to make again says which, and what differed, in the console.

  ```quillo
  component Keys() {
      let m = { b: 1, "10": 2, a: 3 }
      <p>{join(keys(m), " ")} / {join(sort(keys(m)), " ")}</p>
  }
  ```

  Both sides write `b 10 a / 10 a b`.
- A top-level constant holding an error value (`let bad = int("x")`) is an error value
  in a component too, `is_err` true, its text hidden as the server hides a builtin's;
  it was a map there.

## Composition

Views and components nest like HTML: a capitalized tag renders another view or
component, its attributes are the props, and what is between the tags arrives as the
`children` parameter, or `null` for a tag with nothing between *(since 0.7)* (`<Card title="x"/>`),
on the server as in the browser, so `children == null` tells the two apart,
and `quillo check` warns on `str(children)`, which is `"null"` then. A component is used by its tag: called as a function (`let make = Dead`, then
`make()`, or given to `map`) it would show and never answer, so it is an error, and `quillo
check` says so.

```quillo
view Card(title: str, children) = <section.card><h2>{title}</h2>{children}</section>

component Counter(label: str, start: int = 0, on_change = null) {
    state n = start
    <p>{label}: {n} <button onclick={() => { n += 1; on_change && on_change(n) }}>+</button></p>
}

component Panel(header, children) {          // `header` is a named slot: any HTML
    state open = true
    <div>
        <button onclick={() => { open = !open }}>{header}</button>
        {open && children}
    </div>
}

component Dashboard() {
    state total = 0
    <Card title="Counters">
        <Counter label="Apples" on_change={(v) => { total = v }}/>   // child to parent
        <Counter label="Pears" start={3}/>
        <Panel header={<b>Details</b>}><p>Last change: {total}</p></Panel>
    </Card>
}
```

- **Down:** props. **Up:** pass a function (`on_change`) and call it. A call of a
  function given as a prop is waited for, so what it gives is what the child gets: a
  callback that only sets state (`cb={() => { x = 1 }}`) gives `null`, and so does one
  that ends in a page's Promise (`cb={() => js("Promise.resolve")}`) once it is done. A
  child that must know whether its caller finished has the caller give `true` when done,
  or calls a `done` function it is given. There is no
  context: what is narrower than the page goes down as props. What the whole page shares
  is a [page state](#page-state), `state cart = []` at the top of the program, which
  components placed separately in a page read and set alike *(since 0.8.5: none; they
  shared through the server)*.
- Props are passed live: a child shows its parent's new value without either running
  again. Each component keeps its own state; give components in a list a `key={...}`
  so each keeps its own (a new key makes it afresh). A key is text or a number: a list
  or a map as a key never matches, and remakes its row each time.
- A view or component takes only the parameters it declares: there is no rest
  parameter, so `id`, `data-*` or a class meant for its root element is passed as a
  parameter it declares (`<Button id="x">` is an error unless `Button` has `id`).
- A component may show itself (a tree of comments), as long as it stops somewhere.
- There are no portals and no refs: `onmount={(el) => { box = el }}` with `state box =
  null` keeps an element. What must be drawn over the rest of the page (a menu, a tip, a
  modal) is not moved to the end of `<body>`: it goes in the browser's top layer, from
  where it is written (see [Layers](#layers)).
  An element the program does move out of its component, with `js(...)`, is the program's
  to take away: it stays on the page, with nothing behind it, after the component goes,
  unless its `@mount` returns the cleanup
  (`@mount={(el) => { js("document.body.appendChild", el); return () => el.remove() }}`).
- What reads a prop follows it, as what reads state does: a place in the markup that
  shows it (`{label}`, `class={...}`), a `let` (`let doubled = count * 2`), a statement
  (`if active { every(1000, tick) }` starts and stops with it), `live(load, id)` (loads
  again when `id` changes), and a prop passed on to a child. A handler reads its value
  when it runs.
- `state x = prop` reads the prop once, when the component starts: state is the
  component's own. To follow the parent, read the prop (or a `let` of it); to start over
  when it changes, give the component a `key` that changes with it. There is no hook
  that says the prop changed under a state copied from it: the `key` starts afresh, and
  loses what was typed.
- A function called in markup with a state, `{tick(on)}`, is called again at each change.
  When its markup comes out the same shape and nothing in it follows state itself, the
  page's elements are kept and take the new attributes, text and handlers, so an input in
  it keeps its focus and what was typed. What a person changes (a field's `value`, a box's
  `checked` or `indeterminate`, an option's `selected`, `open`, a player's `muted`) is
  written only when the markup writes it and says something new: a field with
  `value={v}` follows `v`, and one without keeps what was typed, ticked, picked or opened.
  To start the markup afresh, give its root a `key` that changes. A function
  whose markup changes shape is made
  anew, and its input loses the focus: there, use a `view`, whose props are live.
- A plain function used as a tag (`<Row item={x}/>` where `Row` is neither a view nor a
  component) is called again as a whole when what it is given changes.
- Views are plain functions: they have no state and add nothing to the browser bundle
  unless a component uses them. So an event attribute (`onclick={...}`) in a view, in a
  route's own markup or in a plain `fn`'s markup that a page places outside any component
  never runs, as no code of the page's holds it: `quillo check` says so (`` `onclick` in
  view Tip never runs: Tip is placed in a page (main.qwe:18), not in a component ``). Make
  it a component, or place it inside one.
- A component placed directly in a page gets its props from the server, so they must
  be data (no functions, no HTML values), and they stay as the page was made: nothing
  above it changes them. Inside another component, props can be anything (callbacks,
  HTML, other values), and follow that component's state. A component's `state` must be
  data wherever it is. `quillo check` does not see a prop or state that is not: the page
  fails as it renders (`prop header of <D> is html, which cannot be sent to the
  browser`). `children` placed from the server travels as its HTML.

## Layers

What is drawn over the rest of the page (a menu, a tip, a picker, a modal, a note) belongs
in the browser's *top layer*. An element there is above every `z-index`, wherever it is
written in the markup, and the one opened last is on top. Nothing is moved and no number
is chosen: Quillo keeps no z-index counter and no scale of its own, because the browser
already orders these *(since 0.9.1)*. Two things put an element there:

- **`popover`**, for menus, tips and pickers. A button opens and closes it with
  `popovertarget`, with no handler. It stays open while the component's state changes,
  and closes on Escape or a click outside (`popover="manual"` stays until the page
  closes it).

  ```quillo
  component Menu() {
      state picked = "none"
      <nav>
          <button popovertarget="menu">Menu</button>
          <div id="menu" popover>
              <button onclick={() => { picked = "Rename" }}>Rename</button>
              <button onclick={() => { picked = "Delete" }}>Delete</button>
          </div>
          <p>{picked}</p>
      </nav>
  }
  ```
- **A modal `<dialog>`**, for what must be answered before going on. `showModal()` opens
  it, and the browser then keeps the focus inside, closes it on Escape, and puts the rest
  of the page out of reach of the mouse, the keyboard and screen readers. `<dialog
  open={x}>` opens a dialog that is *not* modal: it stays in the page's flow, under any
  `z-index` above it.

  ```quillo
  component Edit() {
      state name = "Ana"
      state editing = false
      <section>
          <button onclick={() => { editing = true }}>Edit {name}</button>
          {editing && <dialog @mount={(el) => { el.showModal() }} onclose={() => { editing = false }}>
              <input bind:value={name}/>
              <form method="dialog"><button>Done</button></form>
          </dialog>}
      </section>
  }
  ```

  The dialog is made when `editing` turns true and opened as it is mounted; Done (a
  `<form method="dialog">`) and Escape close it, and `onclose` takes it away.

Newer attributes do more with no handler, in the browsers that have them: `<button
commandfor="edit" command="show-modal">` opens a `<dialog id="edit">` (Chrome 135,
Firefox 144, Safari 26.2), `closedby="any"` closes it on a click outside (Chrome 134,
Firefox 141, not Safari yet), and anchor positioning places a popover by its button
(`anchor-name` on the button; `position-anchor` and `position-area` on the popover:
Chrome 125, Safari 26, Firefox 147). `quillo check` takes them all. `showModal()` in
`@mount` works in every browser Quillo serves.

`z-index` is for what stays in the page's flow: a sticky header, an action bar, the
arrows of a carousel. It orders elements only inside one stacking context, which any
positioned element with a `z-index` starts. So a menu at `z-index: 9999` inside a header at
`z-index: 10` is under a toolbar at `z-index: 20` that comes after the header, and no
bigger number gets it out. A `popover` does.

Quillo's own overlays are in the top layer too. [`ask` and
`notify`](#components) are above any `z-index` and any open modal: a question asked from
inside a modal stacks over it, and notes shown while a modal is open are put inside it
*(they were plain `<div>`s under both)*. Under [`--watch`](#what-a-save-keeps), the box
that says a save did not load is shown over an open modal as well, and a save keeps an
open popover open.

## Styling a component

A component or a view carries its own CSS. You write it with the component, and Quillo
sends it to the browser in a stylesheet of its own: nothing is written into the page's
HTML for it. The components on [quillolang.org/components](https://quillolang.org/components/)
all work this way.

**Write it at the start of the body**, before the markup:

```quillo
component Card(title: str) {
    style css`
      .title { color: darkred }
      .title:hover { text-decoration: underline }
    `
    state open = false
    <div.card><h2.title>{title}</h2><button onclick={() => { open = !open }}>More</button>{open && <p>More about {title}</p>}</div>
}

route GET / = <html><head><title>Cards</title></head><body><Card title="Hello"/></body></html>
```

The page has a link to the sheet in its `<head>`, and each element the component writes
carries the component's attribute:

```html
<link rel="stylesheet" href="/_quillo/s/a1ce371646f1b209.css">
...
<h2 class="title" data-q-1df36318="true">Hello</h2>
```

`/_quillo/s/a1ce371646f1b209.css` holds the component's rules, made to need that
attribute, so they style the card's `.title` and no other:

```css
.title[data-q-1df36318] { color: darkred }
.title[data-q-1df36318]:hover { text-decoration: underline }
```

**Or keep the CSS in a file of its own**, beside the program, and give `style` its text:

```quillo
let card_css = read_file("card.css")     // read once, as the program starts

component Card(title: str) {
    style card_css
    <div.card><h2.title>{title}</h2></div>
}
```

Any text will do: a `.css` file read with `read_file`, or a `` css`...` `` kept in a
variable. It is scoped and sent the same way.

**Scoped, or as written.** `style` scopes the rules to the component (above). `style
global` sends them with their selectors as written, for a library whose class names are
its own already. That is what the downloadable components do: each one is a `.qwe` file
with its CSS in a variable and `style global` in its body, so copying the file brings the
styles along.

```quillo
// ui/collapsible.qwe, from the kit (shortened)
let collapsible_css = css`
.ui-collapsible { min-width: 0; color: var(--ui-fg); font: 15px/1.5 var(--ui-font); }
.ui-collapsible > summary { display: flex; align-items: center; gap: 8px; cursor: pointer; }
`

view Collapsible(title: str, children) {
    style global collapsible_css
    <details class="ui-collapsible"><summary>{title}</summary><div>{children}</div></details>
}
```

The kit's `ui_css` (its colours, fonts and the `--ui-...` variables the rules use) is the
one stylesheet a page itself puts in: `<style>{ui_css}</style>` once, in the `<head>`.

**What reaches the browser:**
- A page is sent the styles of the components and views on it, and of those they can
  show later in the browser (a `<Note>` that appears after a click), joined into one
  sheet, `/_quillo/s/<hash>.css`. A page that shows none gets no sheet.
- Its name comes from what is in it: two pages with the same components share one sheet,
  and the browser keeps it for good (`Cache-Control: public, max-age=31536000,
  immutable`). When the CSS changes, so does the name.
- The same attribute and rules on the server and in the browser, so a component the
  browser draws again keeps its style.

**What a style cannot do.** It is the same for every use of the component, so it cannot
read the component's parameters or state. For a style that changes with them, set a class
(`<div class={{ open: open }}>`) or a `style={...}` on the element. A page's own
`<style>`, or a `.css` file under `public/` linked from the page, is for what belongs to
no component: the page's layout, its fonts.

More: `:global(...)`, scoped `@media` and the other rules, a `style` for all of a file's
components, `style_with` for PostCSS or Tailwind, and what `quillo check` says of a class
nothing writes are in [HTML literals](#html-literals).

## JavaScript libraries

A component can hand an element to a library (a chart, a map, an editor) and call into
it. Name the library on a line that starts with `client` *(since 0.7)*, then call it as JavaScript does:

```quillo
client "https://cdn.jsdelivr.net/npm/chart.js@4.4.1/dist/chart.umd.min.js" use Chart
client /assets/leaflet.js use L
client "https://cdn.jsdelivr.net/npm/canvas-confetti@1.9.3/dist/confetti.browser.min.js"
    use confetti

component Sales(points: list) {
    state chart = null
    <canvas onmount={(el) => {
        chart = Chart.new(el, { type: "line", data: points })    // new Chart(el, ...)
        () => chart.destroy()                   // when the canvas leaves the page
    }}></canvas>
    <button onclick={() => confetti({ particleCount: 120 })}>Celebrate</button>
}

component Where() {
    <div class="map" onmount={(el) => { L.map(el).setView([14.6, 121.0], 12) }}></div>
}

route GET / = <html><body><Sales points={load_points()}/></body></html>
```

- `client <script> use Name`: `client` says this runs in the browser, and the path says
  where it comes from: an address (a CDN) or a file of your own, ending in `.js` or
  `.mjs`. `Name` is what the script defines on the page (`Chart`, `L`, `confetti`,
  `dayjs`): the name the library's own documentation uses, in its case. Several from one
  script: `client /assets/leaflet.js use L, LeafletDraw`; another name for one:
  `client "..." use Chart as ChartJS`. Quotes are optional, as for every path; put an
  address in them, so editors do not read its `//` as a comment.
- A long address may leave its `use` to the next line, as `confetti` does above, so the
  names stay at the left. `quillo fix` breaks a line this way when it would be long.
- `client`, `preload`, `preconnect` and `module` are still names everywhere else:
  `client / 2` is a division. It is the `use` after a file that makes the line an import.
- Each file that calls a library says so, as for any name: another file that calls
  `Chart` writes the same line. The page still loads the script once. A file taken whole
  does not pass its browser names on: one used through it is warned of, with the
  `client` line to write. One name from two scripts (or a script and a module's export)
  is an error, in `quillo check` and as the program starts, since the page would have
  only the last: take one `as` another name.
- `Name.new(args)` makes an object of a class (`new Chart(el, config)`); `Name(args)`
  calls a function (`confetti()`); `Name.fn(args)` calls one of its functions
  (`L.map(el)`, `dayjs.extend(...)`); `Name.field` reads a value (`Chart.version`).
  What they give is the library's object, whose methods and fields are used as below
  (`chart.update()`, `map.setView(...)`).
- The page loads the script only where a component that uses the library is on it (or
  one it can come to show), once, in the order the program names its libraries, before
  the components' own code. A page without such a component loads nothing more. No
  `<script>` tag is written; one you write still works, as below.
- A path (`/assets/leaflet.js`, `assets/leaflet.js`) is from the program's own address,
  under its base path; serve it as any other file (`public/`, or a route with `file()`).
  An address (`https://...`, `http://...`, `//...`, in any case) is loaded as written:
  pin its version. Either may carry a query or a fragment (`/assets/app.js?v=2`). Any
  other kind of address (`ftp:`, `file:`, `data:`) is refused, and so is one with a user
  name or password in it: browsers do not load those, and the page would show it.
- A page loads a library late: when the browser is idle, or at the first touch of a
  component that only answers clicks. To get ready for it sooner, start the line with
  `preload` or `preconnect` in place of `client` *(since 0.7)*:

  ```quillo
  preload "https://cdn.jsdelivr.net/npm/chart.js@4.4.1/dist/chart.umd.min.js" use Chart
  preconnect "https://unpkg.com/leaflet@1.9.4/dist/leaflet.js" use L
  ```

  `preload` has the page's `<head>` fetch the script (`<link rel="preload"
  as="script">`), which suits a library the page uses as soon as it opens, such as a
  chart in its `@mount`. `preconnect` only opens the connection to the script's
  host (`<link rel="preconnect">`), which costs little and suits one a click may need;
  it takes an address, since a path is on the page's own connection. Take one or the
  other: a preload opens the connection itself. Each goes only in
  pages that can load the library, as the script does. A preload is fetched whether or
  not the library ends up used, so keep it for one or two scripts a page needs at once.
- The names are known to `quillo check` and the editor. They are the browser's: on the
  server, while a component renders, `Chart.version` and `Chart.new(...)` give null, as
  `js(...)` does, so call them in `@mount` and event handlers.
- Mistakes say what to do: `Chart(el)` for a class stops with "Chart is a class: make
  one with Chart.new(...)"; a name in the wrong case gives an error value,
  `js_new: chart is not defined on this page (did you mean Chart?)`; so does a script
  that did not load.
- Without `module`, `client` takes a library that sets a global (a "UMD" or "browser"
  build: `.umd.js`, `.min.js`, `.browser.js`). An ES module is below; an npm package
  needs a CDN that serves it as one.

The browser's own objects and classes need no line at all *(since 0.9.4)*: `localStorage`,
`document`, `navigator`, `URL` and the rest are written as JavaScript writes them, in the
places a library's names are:

```quillo
component Theme() {
    state dark = false
    state wide = window.innerWidth              // set once the component is on the page
    <button onclick={() => {
        dark = !dark
        localStorage.setItem("theme", dark ? "dark" : "light")
        document.documentElement.dataset.theme = dark ? "dark" : "light"
        let here = URL.new(location.href)       // new URL(location.href)
        console.log(here.pathname, wide)
    }}>{dark ? "Dark" : "Light"}</button>
}
```

- The names are the page's objects (`window`, `document`, `navigator`, `location`,
  `history`, `screen`, `localStorage`, `sessionStorage`, `console`, `performance`,
  `indexedDB`, `caches`, `customElements`, `visualViewport`) and the classes of the Web
  platform (`URL`, `URLSearchParams`, `AbortController`, `WebSocket`, `Blob`, `FormData`,
  `Image`, `Notification`, the observers, the typed arrays and the like), which are made
  with `.new`: `URL.new(href)`, `Uint8Array.new(4)`. `Image()` without it is an error
  that says so.
- A call is the call `js` makes, `localStorage.setItem(k, v)` as
  `js("localStorage.setItem", k, v)` and `URL.new(href)` as `js_new("URL", href)`, with
  the same checks and the same waiting for a Promise, so all that is said of `js` below
  holds; `eval`, `document.write` and the like are refused here as there. A read gives
  the value as the page has it (`window.innerWidth`, `Notification.permission`), as a
  library's `Chart.version` does; one that is a Promise (`document.fonts.ready`) is
  waited for by `js(document.fonts.ready)`.
- A name of yours comes first, then Quillo's own, then the browser's: a parameter, a
  `let`, a `state`, a function, a type, a builtin, a module or a `client` library's name
  is what the word means wherever it reaches, and only a word nothing has is the
  browser's. So `crypto` is Quillo's module (the browser's is `window.crypto`), a state
  named `history` is the state, and a misspelt name is still an unknown name
  (``unknown name `documnet` (did you mean `document`?)``).
- The window's own functions and values are written with `window.`:
  `window.alert("hi")`, `window.innerWidth`, `window.matchMedia(q)`, `window.fetch(url)`.
  Bare, `alert` is an unknown name, and the error says how it is written.
- JavaScript's language objects are not names: `Math`, `JSON`, `Date`, `Array`,
  `Object`, `Promise`, `Number`, `String` and the like. Quillo has its own for each
  (`math`, `json`, `date`, lists and maps, `int(x)`), which give the same answer on the
  server and in the browser, and the error names the one to use. `js("Math.random")`
  still reaches the page's.
- They are the browser's: while the server renders a component each is null, and so is
  what is read or called through it (`localStorage.getItem("k")`,
  `location.pathname.split("/")`), as a library's names are. Read them in an event
  handler, in `@mount` or in a `state`'s first value. `quillo check` warns of a `let`
  from the page that the markup shows, as it does for `js`, and setting one in the
  component's own body (`document.title = "x"`) is an error: set it in `@mount` or a
  handler.
- Where code runs on the server alone, one is an error, in `quillo check` and when it
  runs: in a route, a `server fn` and at the top level (`` `document` is the browser's,
  and a route runs on the server: use it in a component's event handler or @mount ``).
  A plain `fn` that reads one may be called by a component; a route that calls it is
  told at the call.
- `quillo check` knows what each of them has *(since 0.9.4)*, from a table of the
  browser's interfaces built into Quillo: the web standards' own definitions, with which
  browsers have each member. It follows a chain (`document.body.style`), what a call
  gave (`document.querySelector("#x")`), a class made (`URL.new(href)`), a `let` that
  holds one and is never assigned again, and what `js(...)` names:
  - A member the object does not have is a warning with a near name: ``the browser's
    `Document` has no `querySelecter` (did you mean `querySelector`?)``. It is a
    warning and not an error, as browsers add members faster than a table does and a
    page's own scripts add more. A storage's keys, a data set's, a form's controls and
    the window's globals are names no table lists, so of those only a name near a real
    one is said.
  - Setting a read-only member is an error (`` `origin` of the browser's `Location` is
    read-only: it cannot be set ``), and so is what the runtime refuses of any of the
    page's objects: `el.innerHTML = s`, `el.insertAdjacentHTML(...)`, and
    `el.onclick = f`, whose error names `el.addEventListener("click", f)` and `@click`.
  - Text, a number or a boolean that is called is a warning (`document.title()`), and a
    class handed to `js` is an error (`js(URL, href)`: `URL.new(href)` makes one).
  - A member or a class that Chrome, Firefox, Safari, Android's web view or iOS's web
    view does not have is a warning where it is called, or read through, with no test
    before it: `` `share` of the browser's `Navigator` is not in Firefox or Android's
    web view: test for it before this ``. The test is a read of it by itself, which is
    null where the browser has none: `if navigator.share != null { ... }`,
    `window.Notification != null`. (A `client` library's name that is not on the page
    is still an error value: its script did not load.)
  - With `--strict-null`, a member read of what may be null is a warning:
    `document.querySelector("#x").focus()` is told to test what the call gave first.
    The document's `body`, `head` and `documentElement` are there whenever a page's
    code runs, and are not said.

  A handler's parameter (`(e) => e.target.value`) and a `state` are not known to the
  table, so nothing is said of them; nor is anything said on the server, where the
  place is what is wrong.

  An editor reads the same table: after `document.` it offers the members, an object's
  own before those of the interfaces above it (`title` before `appendChild`), a class's
  `new`, functions and constants after `URL.`, and the members of what a call gave or a
  `let` holds (`let el = document.querySelector("#x")`, then `el.`). Hover on a member
  says what it is, which interface writes it, what it gives and which browsers lack it;
  hover on such a `let` says what it holds. A name of yours with one of these names is
  yours there too, and a word of a page's text is not a name.

An ES module (`import`/`export`) gives names by exporting them, and `module` after the
first word takes them. Nothing goes on `window`: what the module exports is kept in Quillo's runtime, where
the page's scripts cannot reach or replace it, and is called as any library is:

```quillo
client module "https://esm.sh/chart.js@4.4.1" use Chart, registerables
preload module "https://esm.sh/chart.js@4.4.1" use Chart as ChartJS
client module "https://esm.sh/dayjs@1.11.13" use default as dayjs
client module "https://esm.sh/three@0.170.0" use * as THREE
client /assets/helper.mjs use helper

component Scene() {
    <canvas onmount={(el) => {
        let scene = THREE.Scene.new()
        scene.name = dayjs().format("YYYY")
    }}></canvas>
}
```

- Each name is an export, and `as` gives it another name. `default as Name` takes the
  default export, and `* as Name` the whole module (`THREE.Scene.new()`,
  `Name.default(...)`).
- A file ending in `.mjs` is a module without saying so. A `.js` file or an address may be
  either, so `module` says which.
- With `preload`, the page has `<link rel="modulepreload">`, and with `preconnect` a
  connection made for CORS. A module at another address needs its server to send
  `access-control-allow-origin`, as the public CDNs do, and its own imports must be
  addresses too: a CDN such as esm.sh or jsDelivr's `/+esm` rewrites an npm package's.
- A page's components start once its modules are in, so a slow module holds them back,
  and what is done on the page meanwhile is done when they start.
- `quillo check` cannot read a module at an address, so a wrong name is known in the
  browser: an error value where it is used, `gone: /x.js has no export \`gone\``, or
  `/x.js did not load: ...`, and the rest of the page runs. Calling a class without `.new`
  and the rest say what they do for any library.
- `js("Chart")` finds the module's `Chart` too, ahead of a `Chart` on the page. Anything
  else `js` and `js_new` find from the page's globals.

Without `use`, a page's own `<script>` tags work too, and `js` and `js_new` reach what
they define by name:

```quillo
component Sales(points: list) {
    state chart = null
    <canvas onmount={(el) => { chart = js_new("Chart", el, { type: "line", data: points }) }}></canvas>
}

route GET / = <html><head><script src="/assets/chart.js"></script></head>
                    <body><Sales points={load_points()}/></body></html>
```

- `@mount={(el) => ...}` runs once the element is on the page, once in its life (on a
  server's element too, when the component is resumed). A function it returns runs when
  the element leaves the page, or its component does. That is the only lifecycle hook:
  what runs when state changes is a statement that reads it.
- `autofocus` on markup made later (a dialog's field, a row added) is focused once it is
  on the page, the first of several, unless someone is typing in another field; the
  browser itself focuses only what the page had as it loaded.
- A Quillo function handed to the page's JavaScript (an event listener, a callback) is
  called with as many arguments as it declares, so `marker.on("click", () => ...)`
  works, and `off` finds what `on` was given. It runs as the code that handed it over: a
  timer it starts ends with that part of the page, and none starts once that part has
  gone (see [Whose a timer is](#whose-a-timer-is)).
- `js("path.to.fn", args...)` calls a function of the page's scripts, found by its dotted
  name from the page's globals (`js("L.map", el)`, `js("analytics.track", "signup")`),
  and gives its result; `js_new("Chart", ...)` makes an object of a class. `quillo check`
  asks about a first name that is near a browser's own and is not one (``` `AudioContex` is not
  a standard browser global (did you mean `AudioContext`?) ```); the typed arrays
  (`Float32Array`, `Uint16Array`), the graphics and audio classes and the window's own
  values are known to it *(since 0.9.4: `js_new("Float32Array", xs)` was asked
  whether it meant `Float64Array`)*. The name may be written without its quotes,
  `js(navigator.clipboard.writeText, text)`. A library's name from `use`, and one of
  the browser's own written bare (`localStorage.setItem(k, v)`, above), is the same call
  written as JavaScript reads, with the same checks.
  The name is written in the code: one from data could reach anything on the page, so a variable is
  an error when the program loads, as are `eval`, `Function` and the like.
- A map reaches the page's JavaScript as the object it is, but one holding a key that is
  an array index (`"0"` to `"4294967294"`) out of JavaScript's order: that one reaches it
  as a plain copy, its keys in JavaScript's order, so `URLSearchParams`, `Headers` and
  deep-equality libraries take it, and what page code changes in that copy does not
  show in Quillo. What a program's function called by page code returns is handed over
  the same way.
- Objects from the page (elements, a library's objects) have their properties and
  methods as fields: `el.value`, `chart.update()`; and their fields can be set:
  `el.value = ""`, `el.scrollTop += 100` (only theirs: a map's fields are made anew,
  with `set` or `{ ...m, name: v }`). A plain `fn` may set them too, on a parameter of
  no declared type that a component hands it (`fn paint(ctx) { ctx.fillStyle = "red" }`,
  called as `paint(el.getContext("2d"))`), so drawing code is shared by components;
  run on the server, it is an error there. `innerHTML`, `outerHTML`, `srcdoc` and `on...` are
  not set, and nothing is set to a `javascript:` URL. What runs text as code or HTML is
  refused: `eval`, `Function` and its kin, `setTimeout` and `setInterval`,
  `insertAdjacentHTML`, `document.write`, `DOMParser`, `setAttribute("on...")`, script
  elements, nodes of another document, `javascript:` URLs (in lists and maps too) given
  to the page's functions, and what steps around these checks (`Reflect.set`,
  `Object.assign`, `Function.prototype.call`). Markup in the component does all of that
  safely.
- These checks are a guard-rail against mistakes, not a security boundary. Code that
  calls into the page can do what the page's scripts can, and a program set on it can
  find ways through (a library function that writes HTML, a function of the page
  reached inside data the page gave back, a `blob:` page opened in a frame). Keep data
  out of what `js` calls, as you would in JavaScript.
- A Promise a page's function gives (`navigator.mediaDevices.getUserMedia`, `fetch`) is
  waited for where code can wait, as a `server fn` call is: in an event handler, in
  `@mount`, in a `state` initializer, and in the component's `let` functions that its
  markup does not call (`let locate = () => { ... }`, then `onclick={locate}`): `let cam =
  js("navigator.mediaDevices.getUserMedia", { video: true })` is the stream, or an
  error value if it was refused. The same holds for a method of what the page gave
  (`img.decode()`, `audio.play()`) and for a function given as a prop, so there is one
  rule: a call of the page's that gives a Promise is waited for where code can wait.
  Elsewhere (a function `map` calls, a function the markup calls, a statement that runs
  again, a top-level `fn`), with `.then`, `.catch` or `.finally` after it, and for what
  `js_new` makes (`js_new("Promise", ...)`, kept to be used later), it stays a Promise:
  `js("load").then((x) => { data = x })`. `type_of` calls one `promise`. A function of the
  program's that the page calls with `undefined`, as `.then` does for a Promise of
  nothing, is given `null`. To wait for what `js_new` makes, and
  catch its failure, wrap it: `js("Promise.resolve", js_new("Promise", ...))`.
- A handler pauses only where something waits. A block in it (`match`, `if`, `for`) is
  made to wait only when something inside it waits; a call of a module's function
  (`date.`, `re.`, `money.`, `math.`, `stats.`, `vec.`) is never waited for; and a call of
  a function compiled here (the component's own, or a top-level `fn`) that is known to
  give no Promise is not waited for, so it can be given to `map`, `filter` and `reduce`.
  A state started from a module's function is set at once, in a component made later
  too. A component's own function named like a method of the page's objects is not
  waited for outside waiting code, so a Promise's executor that throws rejects it.
- A call of the browser's own that gives no Promise is not waited for either *(since
  0.9.4)*: `localStorage.getItem(k)`, `performance.now()`, `document.querySelector("#x")`.
  Quillo's table of the browser's interfaces says what each member gives, and where
  that is text, a number, a boolean, nothing, a list or one of the browser's objects
  the call is made and its value used at once, with no test for a Promise. A handler
  or a loop of such calls does not pause, and a call costs about half of what it did.
  A call the table says gives a
  Promise (`window.fetch`, `navigator.clipboard.writeText`), one it does not say of
  (anything, one of several, a member it has not), a `client` library's and a method of
  a value the page gave are tested and waited for as before. Should a page's own
  script put a function that gives a Promise in the place of a standard one that gives
  none, the Promise is handed over as it is (`type_of` says `promise`); wrap the call
  to wait for it: `js("Promise.resolve", performance.now())`.
- A `let` set from the page (`let w = js("window.innerWidth")`, `js_new(...)`) is null
  while the server renders, so a component that shows it in its markup is made again in
  the browser; `quillo check` warns of it: write `state w = js(...)`, which runs again
  in the browser (below).
- Outside a component (the top level, a route, a `server fn`, a job), `js(...)` and
  `js_new(...)` are an error, in `quillo check` and as the program runs: they call the
  browser, and that code runs on the server, where they gave null without a word
  *(since 0.8.24)*. A plain `fn` that calls one is fine where it is written, as it may
  run in the browser; `quillo check` refuses the call of it where the code surely runs on
  the server, and names the way to the `js`, through other plain functions too:
  `` `lang` calls the browser's JavaScript through `where` (`js` at main.qwe:2), and a route runs on the server ``
  *(since 0.9.4: the check said ok, and every request to the route was a 500)*. What the
  function leaves for the browser is not counted: an element's handler, what it gives a
  component, a lambda it only returns.
- `js_has("navigator.vibrate")` *(since 0.7)* says whether the page has a feature without calling it,
  as `js(...)` would; `false` on the server. A field's `selectionStart` counts
  UTF-16 units, as JavaScript does, and `slice`, `len` and `s[i]` count characters:
  `cursor_index(text, el.selectionStart)` *(since 0.7)* turns the one into the other.
- A `state` initializer that reads the page (`state wide = js("window.innerWidth") > 800`)
  gives null while the server renders the component, and runs again in the browser
  once the component is on the page, which sets the state from what it gives. An
  image's `@load` that came before the code is sent to the image once the code runs
  (its `e.target` is the image), and runs once. A frame or a player with `src={...}` is
  asked for once, unless it has a listener other than a click: that one starts over when
  the code runs, so that it hears its `@load`.
- A name the page does not have (a library's `<script>` left out) gives an error value,
  `js: L.map is not defined on this page`, so a component can say so instead of stopping.
- On the server, `@mount` does nothing and `js` gives null.
- `js` names what it calls in the code (`js("Chart", ...)`, not `js(name, ...)`), which
  `quillo check` says as loading the program does.
- There are no npm packages, `import`s or TypeScript: a library is a script the page
  loads (named with `use`, or a `<script>` tag), and component code reaches it by name. `js("fetch", url)` works, but `http.*`
  is the way.

## Single-page apps

`url()` gives `{ path, query, hash }`: of the request on the server, and of the address
bar in the browser, where what reads it follows it when it changes. (`hash` has no leading `#`,
so `#b` gives `"b"`.) A browser never
sends the hash, so on the server it is `""`, and a component that shows something by
the hash is made again in the browser. A query key given twice keeps the last. Once a
component has called it, clicks on same-site links inside components change the page
without reloading; Back and Forward work. `navigate("/path")` does the same from code;
on a page where no component has called `url()`, it loads that page as a link would.
(Links with a modifier key, `target`, `download` or `data-reload` work as usual.) A link
or `navigate("#spot")` to a spot on the same page goes there as the browser does:
scrolled into view, and CSS `:target` set. `navigate("/page#spot")` goes to the spot
once the new page shows it, and stays at the top if it never does. A `javascript:` or
`vbscript:` URL, however it is written (`  JaVaScRiPt:`), is an error, in the browser
and on the server, as it is for `redirect`: `navigate(next)` after a sign-in, with
`?next=javascript:...`, would have run as the page *(since 0.7)*.

A `navigate` that comes after a wait (a Save that calls the server, then goes to what it
saved) is dropped if the page moved meanwhile by anything but that same run: the person
followed a link, pressed Back or Forward, or a run that started later navigated (of two
searches, the page ends on the second's). Otherwise it goes, even when the component that
asked has gone, as a modal does whose Save closes it. A change of the hash alone is no
move. A link or a form the browser follows itself counts as one, so the page the person
asked for is not taken from them, even when the page stays: an answer of 204, or a file
sent as a download.

```quillo
component App() {
    state cart = []                               // survives moving between pages
    let path = url().path
    <div>
        <nav><a href="/">Home</a> <a href="/products">Products</a> Cart: {len(cart)}</nav>
        {match split(path, "/") | filter((s) => s != "") {
            [] => <Home/>
            ["products"] => <ProductList/>                      // loads with state items = list_products()
            ["products", id] => <ProductPage key={id} id={int(id)} on_add={(p) => { cart = cart + [p] }}/>
            _ => <NotFound {path}/>
        }}
    </div>
}

route GET /rest:path = <html><body><App/></body></html>       // every path renders on the server
```

And the pages it shows, with the `server fn`s that give them their data:

```quillo
let products = [{ id: 1, name: "Kettle", price: 30 }, { id: 2, name: "Teapot", price: 25 }]

server fn list_products() -> list = products | map((p) => { id: p.id, name: p.name })
server fn load_product(id: int) -> map? = products | find((p) => p.id == id)

view Home() = <h1>Welcome</h1>
view NotFound(path: str) = <h1>No page at {path}</h1>

component ProductList() {
    state items = list_products()
    {items == null
        ? <p>Loading…</p>
        : <ul>{for p in items => <li key={p.id}><a href={`/products/${p.id}`}>{p.name}</a></li>}</ul>}
}

component ProductPage(id: int, on_add) {
    state product = load_product(id)
    {product == null
        ? <p>Loading…</p>
        : <div>
              <h1>{product.name}</h1>
              <button onclick={() => on_add(product)}>Add to cart, {product.price}</button>
          </div>}
}
```

Opened at `/products/2`, the server sends the Teapot's page whole. Clicking Products, then
Kettle, changes the address and the page without loading one, each page showing
`Loading…` until its call answers; Add to cart makes the cart 1, and Back keeps it.

Pages load their data with `server fn`s in `state` initializers: on the server while
rendering, in the browser when you navigate to them, where the state is `null` until
the answer comes (show something for `null`). Give a page component a `key` from
its URL (`key={id}`) so a new product starts with fresh state. `navigate` scrolls to
the top; links outside the program's mount, and under `/_quillo/`, load as usual. A
full page load starts every state afresh: keep what must survive one on the server, or
in `localStorage` through `js`. See
[spa.qwe](https://github.com/quillolang/examples/blob/main/spa.qwe), which also answers 404 on the server for unknown paths.

`navigate(path, { replace, scroll })` *(since 0.8.11)*: `replace: true` takes the place of
the current history entry instead of adding one, and `scroll: false` stays where the page
is. Back and Forward give each page its scroll back, once the page is long enough again (at
most 2 s, and not when the person scrolls first). After a move to another path by a link,
focus goes to the new page's `<main>`, else its first `<h1>`, and the new title is said to a
screen reader; never while a field has focus, so a search box that navigates as it is typed
in keeps it. A link pressed while its page is on the way waits for it (3 s at most) rather
than asking twice.

### The page's head

`page_head({ title, description, image, canonical })` *(since 0.8.11)* sets the head of the
page it is called in: `<title>` and `og:title`, the description and `og:description`,
`og:image`, and the canonical link with `og:url`. A layout, a page inside it, or a
component deep in the page may call it, and the innermost call wins, key by key; what it
leaves out stays the outer call's, or the head's own:

```quillo
view Layout(title: str, children) {
    page_head({ title: `${title} · Shop`, description: "Teapots and kettles" })
    return <html lang="en">
        <head><meta charset="utf-8"/><title>Shop</title></head>
        <body><nav><a href="/">Home</a> <a href="/teapots/2">Teapot 2</a></nav>{children}</body>
    </html>
}

view Teapot(id: int) {
    page_head({ title: `Teapot ${id} · Shop`, image: "/img/teapot.png", canonical: `/teapots/${id}` })
    return <article><h1>Teapot {id}</h1></article>
}

route GET / = <Layout title="Home"><main><h1>Home</h1></main></Layout>
route GET /teapots/id:int = <Layout title="Teapots"><main><Teapot id={id}/></main></Layout>
```

`/teapots/2` is sent with `<title>Teapot 2 · Shop</title>`, the layout's description, and
`og:image` and the canonical link as whole addresses (`https://shop.example/img/teapot.png`,
from [`page_url`](#the-pages-address)); the layout's own `<title>` is replaced, not written
twice.

- The values are text, escaped; `null` says nothing (the outer value stands). `image` and
  `canonical` take a path starting with `/` or an `http(s)://` address; `javascript:` and
  `data:` are refused. Any other key is an error that names it (`` `page_head` has no key
  `titel`: it takes title, description, image and canonical ``).
- On the server it writes the head the page is sent with, so a link's preview and a search
  engine read it. In the browser it follows state: a component's `page_head({ title:
  `${n} unread` })` changes the tab's title as `n` changes, and when the component goes, its
  values go with it. The page is read as the browser reads it: the tags go in its head, and
  where the browser ends the head early (at text, or an element that is not a head element,
  such as an `<svg>` or a custom element), just before that; a `<title>` in an `<svg>`, a
  `<template>` or a script is not the page's, and stays. A page with no `<head>` gets the tags
  where the browser makes its head, before the `<body>`; a part of a page (a route that gives
  an `<li>`) gets nothing.
- A `<noscript>` in the head (a tracking pixel's) is read both ways: as text by a browser
  with scripts, as tags by a crawler without them, which is what reads `og:` tags and the
  description. So the tags go before the head's first `<noscript>`, and a title,
  description or canonical link inside one is cut, leaving exactly one of each for either
  reader; the rest of the noscript (its pixel, a style sheet) stays as written.
- Not followed yet: inside a `<template>`, the reading follows 64 open elements without
  the browser's implied end tags, so a `</template>` in a CDATA section after many unclosed
  elements can end the template early.
- In a deferred part (`state x = defer(...)`), it reaches the browser only, after the page
  is sent, and the log says so.
- A component inside `<head>` is an error in `quillo check` (`a component cannot stand in
  <head>`: the island it is written as would end the head there); call `page_head` from it
  instead. A `view` there is fine.
- A program's own function named `page_head`, `page_url` or `moves_in_place` hides the
  builtin, with a warning (`` `page_url` hides the builtin `page_url`: the program's own is
  used everywhere, so pick another name ``).

### The page's address

`page_url()` *(since 0.8.11)* is the page's public address, `page_url("/img/card.png")`
another path's: scheme, host, the [`--base`](#options-of-quillo-run) prefix, and the
path, for an `og:url`, a share link or an email:

```quillo
route GET /posts/id:int = <html>
    <head><meta property="og:url" content={page_url()}/></head>
    <body><a href={page_url("/img/card.png")}>Card</a></body>
</html>
```

The scheme is `https` only behind a proxy [`--trust-proxy`](#options-of-quillo-run) names
(or FastCGI's word), as a visitor's `X-Forwarded-Proto` is not taken; the host is the first
name of [`--allowed-hosts`](#options-of-quillo-run) when it is given, else the request's.
An address that is already whole is given back as it is; a path not starting with `/`, and
`//host`, are errors.

### Routes that move in place

`moves_in_place()` *(since 0.8.11)*, at the top of the program, makes every page of the
program a page of one app: a same-site link, or `navigate`, fetches the route's page and
puts it in place of the current one, with no load, and Back and Forward do the same.
Without it, links and `url()` work as above.

```quillo
moves_in_place()                       // at the top: links and navigate() move in place

state visits = 0                       // page state: kept across moves

component Cart() {
    state items = 0                    // on every page, the same props: kept too
    <button onclick={() => { items = items + 1 }}>Cart: {items}</button>
}

component Search() {
    state q = ""
    <input value={q} oninput={(e) => { q = e.target.value }}/>
}

view Layout(title: str, children) {
    page_head({ title: `${title} · Shop` })
    return <html lang="en">
        <head><meta charset="utf-8"/><title>Shop</title></head>
        <body>
            <nav><a href="/">Home</a> <a href="/about">About</a> <Cart/></nav>
            <main>{children}</main>
        </body>
    </html>
}

route GET / = <Layout title="Home"><h1>Home</h1><Search/></Layout>
route GET /about = <Layout title="About"><h1>About</h1></Layout>
```

From `/` to `/about` and back, the cart keeps its count: page states keep their values,
and a component that is on both pages, the same component, the same one of its name (the
first `Cart`), with the same props, keeps its state. The rest (`Search` here) start from
what the server sent. The head is the new page's, its title said to a screen reader.

- The page is fetched read-only, as a prefetch is: a `GET` that would write (a
  [`route writes`](#routes), or one that writes as it runs) is answered so, and the page is
  loaded the usual way instead, so its effects run once. A move is never served from the
  browser's cache.
- A move is a full load instead when the two pages differ in what a swap would carry over
  wrongly: another program or mount, another version of the program (a deploy since), other
  scripts in the head, another content security policy or frame and permission headers, or
  another visitor (signed out, or in as someone else). Each page carries a key of these,
  signed with `QUILLO_SECRET`; a page whose key differs, or that has none, is loaded. A page
  whose key holds the visitor is sent `cache-control: private`.
- Only `GET` pages move in place. Back to the page a form's `POST` answered is the
  browser's, and posts nothing again.
- A program that moves in place gives each page the whole program's components, so any
  page can show any of them. A page with a script of its own (`<script>` in its body) is
  loaded, not moved into, so the script runs; Quillo's own scripts carry `data-quillo`. A
  redirect is followed, and the address is where it ended; a link to a file, or with
  `data-reload`, a modifier key or `target`, is the browser's as before.
- A real load (a reload, a link with `data-reload`, another site and back) starts every
  state afresh.

## Live data

`live(load, ...args)` makes component state follow the server: `load` (a `server fn`)
runs again, and what shows the state follows it, whenever something it read changes, for
anyone, not only when this page acts.

```quillo
db.open("notes.db")
db.exec("create table if not exists notes (id integer primary key, text text not null)")

server fn load_notes() -> list = db.query("select id, text from notes order by id")

server fn add_note(text: str) -> map = db.exec("insert into notes (text) values (?)", text)

component Notes() {
    state notes = live(load_notes)  // every open page sees new notes
    <div>
        <ul>{for n in notes => <li key={n.id}>{n.text}</li>}</ul>
        <form action={add_note}>
            <input name="text" placeholder="A note"/>
            <button>Add</button>
        </form>
    </div>
}

route GET / = <html><body><Notes/></body></html>
```

The form calls `add_note`, and nothing sets `notes` by hand: the insert writes `notes`, so
every page whose loader read it runs `load_notes` again, this one included, and the list
grows on each. A note added from anywhere else (another tab, another visitor, a
`POST /_quillo/rpc/add_note`, a route) shows the same way.

- `live` takes a `server fn` by its name (not a lambda, not a variable holding one),
  and in a component only as a `state` initializer: `state notes = live(load_notes)`.
  The checker refuses other forms. In a route or a view it calls the function once and
  follows nothing: live data is a component's.
- A `live` answer nests 10,000 levels at most (lists, maps and errors, counted together);
  a deeper one is a runtime error *(since 0.8.28; it stopped the server)*. A plain call
  of a `server fn` answers a value of any depth.
- Its arguments are followed too: `live(load, id)` runs `load` again with the new `id`
  when the prop or state it came from changes, and an answer still on its way for the
  old one is dropped. They are sent as JSON, so they must be data. Until the new answer
  comes, the state keeps the old one: `waiting(grid)` is true meanwhile (and while a
  page the browser made waits for its first), so a grid titled December can say that it
  still shows November: `<table class={waiting(grid) ? "stale" : ""}>`. On the server it
  is false, since the server renders with the answer.
- What a loader *reads* is recorded: the tables in its queries (`from notes`,
  `join users`, in subqueries too; a schema's prefix is dropped, so `a.notes` and
  `b.notes` are one table) and the global variables it uses (`todos`; a global holding
  a function is not followed). What any code *writes* is announced: `insert`, `update`,
  `delete`, `truncate`, `create`, `alter` and `drop table` through `db.*`
  (`insert ... select` writes one table and reads another), and assignments to globals.
  This works the same with SQLite, PostgreSQL and MySQL, and with data kept in variables.
  Not seen: what a trigger, a stored procedure or a `copy` writes, writes to the tables
  behind a view a loader reads (the view's name is what is recorded), and MySQL's
  `delete t from t join u` form. Publish a topic for those.
- Topics have names: a table is `db:notes` (`db@55c8e71313e4:notes` on a connection from
  `db.connect`, by a label made from where the database is, the same for every spelling
  of it: see [Several databases](#standard-library-several-databases)), a global `var:todos`, and `publish("thread:7")` what it
  says. With tenants, every topic but a global's belongs to the tenant, so a `publish`
  wakes only the same tenant's pages; in a mounted program they are the mount's.
  `watch` and `publish` take several topics at once; `unwatched(f)` calls `f` with
  nothing. A topic is 1 to 256 bytes of any characters, a comma too; an empty or longer
  one stops `watch` and `publish` with an error, where the page never heard of it.
- A topic ending in `:*` is a wildcard: `publish("room:*")` wakes every page following a
  topic under it (`room:7`, `room:lobby`), and `publish("db:*")` every table's. So a
  topic built from a visitor's text must not end in `:*`: write `` `room:${id}` `` with
  an `id` the program checked (an int), not one taken as it came.
- Topic keys stay the same across visitors and restarts so cached pages keep updating, so
  whether and when a topic changes is not secret from anyone who once loaded that page:
  keep emails, tokens and other private text out of topic names.
- A loader that gives an error value makes the state that error value, sent whole. A load
  that fails leaves the page's state as it was, and the console says so once:
  - for want of a connection, or with a 408, a 429 or any 5xx (the program's own `reply
    500 {...}`, a proxy's 502, 503 or 504), it is tried again after a second, then two,
    doubling up to 8 s and spread out (4 to 12 s), and never before the server's `Retry-After` (up to
    5 minutes), until one comes back; a change heard meanwhile is not lost. A newer load,
    or the component leaving the page, ends the tries. They leave `waiting()` false, so a
    page written `waiting(r) ? spinner : list` keeps its list through a server's restart;
    a first load, or one for new arguments, stays waiting until it comes;
  - when the loader's own code fails (a runtime error, or a run past
    [`--max-compute`](#options-of-quillo-run)), with another 4xx, or with an answer that
    is not the server's (a sign-in page a proxy sent), it is not tried again: the next
    change tries. A component the browser made whose first load fails in the loader's own
    code follows nothing until it is made again.
- A page may follow at most 256 topics; past that, the rest hear nothing. A list too
  long for an address goes after it, so long topics are heard too.
- Inside `db.transaction`, a table's announcement waits for the commit, and is dropped
  on rollback. A global's waits for the outermost transaction to end, whatever its
  outcome, since a global keeps its value through a rollback: pages are told it, where
  they kept showing the old one.
- `publish("topic")` announces anything else, and `watch("topic")` inside a loader
  subscribes to it.
- What a loader reads includes what the functions it calls read: a `me()` that looks up
  the `sessions` table makes every loader calling it run again when anyone signs in.
  `unwatched(() => me())` calls it without following what it reads, though what it read
  still makes the run the viewer's own. Keep what changes often but is not shown (view
  counts, last-seen times) in a table of its own, so writing it wakes no page.
- A field of a global map, read as `world.scores`, is a topic of its own
  (`var:world.scores`): a loader that shows it runs again when that field changes, not on
  every write to the map, even 20 times a second from a game's loop. Assigning the map
  announces each top-level field whose value changed (what `{ ...world, tick: t }` keeps
  is unchanged), and the map itself, for what reads it whole (`world`, `keys(world)`,
  `world.len`, a field it lacks). Deeper fields are not followed apart: `world.scores.ana`
  follows `scores`.
- A write to a table wakes every loader that read the table, whatever rows it read:
  a reply in one thread runs `load_posts` again on every open thread page. To follow
  one thread only, read the table `unwatched` and watch a topic of its own, which the
  code that writes publishes:

  ```quillo
  server fn load_posts(thread: int) -> list {
      watch(`thread:${thread}`)
      unwatched(() => db.query("select * from posts where thread = ?", thread))
  }

  server fn reply_to(thread: int, text: str) {
      db.exec("insert into posts (thread, text) values (?, ?)", thread, text)
      publish(`thread:${thread}`)
  }

  component Thread(id: int) {
      state posts = live(load_posts, id)
      <section>
          {for p in posts => <p key={p.id}>{p.text}</p>}
          <form action={reply_to}>
              <input type="hidden" name="thread" value={id}/>
              <textarea name="text"></textarea>
              <button>Reply</button>
          </form>
      </section>
  }

  route GET /threads/id:int = <html><body><Thread id={id}/></body></html>
  ```

  A reply on `/threads/7` shows on every page open on thread 7; pages on thread 8 do not
  run their loader for it.
- A loader runs again as a call from the page, with the page's cookies, so `session()`
  inside it is the viewer's session. So what should happen when new data arrives for a
  viewer (marking posts or messages read) is done in the loader: a component's code
  cannot call a `server fn` when state changes, but the loader is that call. A page
  whose loader writes is not prefetched (see [Prefetching](#routes-prefetching)); it is made
  when the link is followed. What a loader writes does not wake that loader again on its
  page, since its answer has it already (pages showing it elsewhere are woken), and a
  statement that changed no row (`update messages set seen = 1 where seen = 0`, once
  everything is seen) is not announced at all: a loader that marks what it shows as
  read runs once for each change, not for ever.
- The server renders the first value; the page keeps one WebSocket open
  (`/_quillo/live`, served by its own thread), down which the server streams each
  change to its topics (the names, with a sequence number; a ping every 20 s when
  nothing changed), and calls the loader again, so a page gets the latest value, not
  every change in between: changes made while a page was disconnected are caught up on
  when it comes back. A WebSocket, because browsers
  allow only six HTTP/1.1 connections to a host across all tabs: requests left
  waiting would hold them, and server calls would queue behind them. When the page's
  topics change, as when it moves to another page of a single-page app, it keeps its
  socket and sends the new topics down it, which the server follows at once; a page's
  close is answered at once too, so the browser opens the next socket without waiting.
  A socket that has not opened within 3 s goes on trying while the page asks the same
  URL as plain requests, each answered at the first change or after 25 s; when the socket
  opens it takes over, no change missed or shown twice. Where no socket can be had, the
  plain requests carry the changes and a socket is tried again later each time, after 1
  to 3 s, doubling up to 8 s (4 to 12 s spread). A connection
  that drops is opened again after a second or so, spread out, and at once when the browser
  says it is back online (`online`), or regains focus or visibility (`focus`, `visibilitychange`)
  while disconnected, without waiting out its backoff; after a restart pages
  ask for their data over a second, so that they do not all come at once; when the
  server cannot be reached, the page waits longer each time, up to 8 s (4 to 12 s spread), and
  never before a `Retry-After` it was given. A page that falls behind says so once in the
  console (`live updates are not reaching this page`): at the third failure in a row, or
  at once when it is told to wait or refused (a 4xx other than 408 and 429, or an answer
  that is not the server's, not asked again until the next socket fails). On Windows the
  server answers a close at its next 5 s check, and a page whose topics change opens a new
  socket for them, as before. A tab
  in the background keeps its connection and runs its loaders as a visible one does. A
  page on another site cannot open it (403).
- A server keeps at most 4096 such connections open (live data, [`--watch`](#options-of-quillo-run) reloads,
  channels over a WebSocket or WebTransport), and at most 256 for one client: an IPv4
  address, or an IPv6 /64 network *(since 0.8.9: channels over WebTransport were not
  counted)*. Past that, a page is
  answered `503`, keeps what it shows, says so once in the console, and asks again when
  told. The server says so once in its log, and `quillo_live_refused_total` counts them.
- **Behind a proxy, name it.** Every visitor is then the proxy's address, so without
  this only 256 pages get updates. Start the program with [`--trust-proxy`](#options-of-quillo-run), naming the
  proxy, `quillo run main.qwe --trust-proxy 127.0.0.1` (addresses or networks,
  comma-separated): it believes `X-Forwarded-For` on connections from those: the client is
  the nearest address in it that is not one of them, for this limit, for `request.ip` and
  everywhere else. From any other address the header is ignored, as a client can write
  it. When one address really is many visitors, as an office is, [`--live-per-client 1000`](#options-of-quillo-run)
  raises the limit.
- Only changes made through Quillo are seen: a row changed by another program
  (`psql`, a script) does not wake pages.
- One change wakes the pages showing it, and no others, and they all ask at once. The
  first change goes to a page at once; what comes within a tenth of a second or so after
  it goes as one, so a burst of writes is a few refreshes, not one each.
  `live({ every: "2s" }, load)` asks for a gap of its own between a page's refreshes,
  as `500`, `"500ms"`, `"2s"` or `"1m"`, written here as it is.
- A loader's run is shared by the pages that ask, within two seconds, for the same
  function with the same arguments, `Host` and tenant while nothing it read has changed:
  fifty open boards run `load_board` once, and that goes for a page's first load too.
  Calls that come while a run is under way wait for it. A run that read the visitor
  (`session()`, cookies, `request`, the locale), wherever in the run it read it, or did
  anything but read (wrote, called a service or plugin, `crypto.token`, `uuid`, `random`,
  set a cookie, took a file, answered with `respond`), is shared with nobody, not even
  the visitor's other tabs, and nothing waits for it. Randomness made in SQL (`select
  hex(randomblob(8))`) is a read, so such a run is shared: make tokens with
  `crypto.token`. `nextval` or a writing function behind a view is not seen either: put
  it in the query. The runs kept for sharing weigh 64 MB at most in all, each weighed at 41
  bytes for each byte of its answer's JSON, the oldest let go first; a run heavier than that
  alone (an answer past about 1.6 MB) is not kept *(since 0.8.9: they were kept by their
  arguments, with no bound)*.
- **What a thousand pages cost** depends on whether the loader is shared. A loader for
  everyone runs once a change however many pages show it. One that reads the viewer runs
  once for each page, on every change to what it read, so with many pages and a busy
  table give each viewer a topic of their own: `watch("user:7")` and an `unwatched` query,
  published by whoever writes. What is in the table does not matter, what the loader
  returns does: each run makes that value's JSON, so return what the page shows (`limit`,
  or `live(load_page, page)`), not the table. A loader giving over 4 MB is said in the
  log. `quillo_live_runs_total` tells runs made from runs shared.
- A page is sent what changed in the value, not the whole value again: the server keeps
  the values pages have (up to 64 MB with the patches, no value over 16 MB; past that,
  those few pages share go first), and answers a page with a patch to its own when the
  patch is the shorter. A patch does not go inside text, so one letter changed in a long
  field sends the field. Lists of rows are matched by their `id` (a number or text; the first of two
  alike counts), rows without one by place, then by content, and what is inside a row
  is patched the same way, so a card moved or renamed on a board of 3,000 costs that
  card. A map whose keys changed order, and a decimal, go whole. The patch applies to
  what the server last sent, so changes the page made to the state meanwhile (a card
  shown moved before the server says so) are replaced as before. An error value is
  never patched.

### Several servers

To run an app on several Quillo servers behind [limer](https://limer.sh), let
them join a `discover` pool with a `broadcast` path; changes made through one
server then wake pages on all of them, with no message broker:

```
app.example.com {
    reverse_proxy {
        discover shop {
            allow 10.0.0.0/8
            broadcast /_quillo/announce
        }
    }
}
```

```sh
export LIMER_ADMIN_SECRET=...        # limer's admin secret
quillo run shop.qwe --port 8081 --register http://10.0.0.1:2019   # on each server
```

- Each server registers (and keeps registering, every 5 seconds; limer drops
  one that stops for 15) and sends the topics it changes to limer's
  `/broadcast`, which passes them to every member (`POST /_quillo/announce`, at
  most 64 KiB). The pool's name is the file's (`shop`), or [`--service`](#options-of-quillo-run). [`--register`](#options-of-quillo-run)
  needs a [`--port`](#options-of-quillo-run) written out, and cannot be combined with [`--instances`](#options-of-quillo-run) (nor can
  [`--watch`](#options-of-quillo-run)): run one instance per server, or several servers.
- limer's admin secret is required: `--register` does not start without
  `LIMER_ADMIN_SECRET`. Each announcement is signed (HMAC-SHA256, with a key made
  from the secret) together with the time and a random nonce; one that is not
  signed so, more than a minute old, or seen before is refused. A server takes
  only the topics it already knows (changed there, or shown on its pages), at most
  256 a message.
- The secret is sent to limer with each registration, every few seconds. To an
  `https://` address the call offers the post-quantum hybrid key exchange
  (`X25519MLKEM768`) first, as every other call of Quillo's does *(since 0.9.4: this one
  call offered the classical groups alone)*. To a plain `http://`
  address on another machine it crosses the network in the clear, and the start says so
  once (`--register http://10.0.0.1:2019 sends limer's admin secret over plain HTTP to
  another machine ...`): keep that network to these servers alone, or register at an
  `https://` address. `http://127.0.0.1`, `localhost` and `[::1]` say nothing.
- What is shared is the database: tables (`db:` topics) and `publish` topics
  are announced. Data kept in variables belongs to each server and is not. Nor are
  channels and media streams: a broadcast reaches the pages on this server, and a
  camera's stream is watched through the server it comes to (see [Channels](#channels)).
- Sequence numbers are per server, and each carries its server's id. A page
  whose live connection lands on a different server (after a restart, or with
  round-robin balancing) loads its live data again once, rather than missing a
  change. `lb_policy sticky_cookie` keeps a browser on one server and avoids
  even that.
- Announcements are delivered once, without retries: a server that cannot be
  reached when one is sent misses it, and its pages show that change only when
  they next load the data (the next change to it, or a reload).
- Sessions need the same `QUILLO_SECRET` on each server.

## Server functions

`server fn` makes a function callable from the browser:

```quillo
server fn add_note(text: str) -> list ! str with db {
    if trim(text) == "" { return err("empty note") }
    db.exec("insert into notes (text) values (?)", text)?
    db.query("select * from notes")
}

component Notes(initial: list) {
    state notes = initial
    state draft = ""
    state problem = null
    <form action={add_note} onsubmit={() => {
        let r = add_note(draft)                    // a request to the server
        if is_err(r) { problem = r.error } else { notes = r; draft = ""; problem = null }
    }}>
        <ul>{for n in notes => <li key={n.id}>{n.text}</li>}</ul>
        <input name="text" value={draft}/>
        <button>Add</button>
        {problem && <p class="problem">{problem}</p>}
    </form>
}

route GET / with db = <html><body><Notes initial={db.query("select * from notes")}/></body></html>
```

The route gives the component the notes there are; pressing Add with the box empty shows
`empty note` under it, and with text the list shows the new note and the box empties. The
`action` is for a browser that runs no JavaScript (see
[below](#server-functions): a form that calls one).

In component code the call is awaited automatically. A call that fails (the
connection drops, the server errors) returns an error value, like `http.*` on the
server, so `let more = load_more() ?? []` carries on and can try again later. It works in event handlers and
in `state` initializers (`state todos = load_todos()`: the server runs it while rendering,
so the page arrives with the data). Calling one while rendering is an error.

The error value's text says what happened: ``server fn `x` could not be reached:
...`` when there was no answer, ``server fn `x` failed (403): ...`` when the server
refused it (400 with the argument that did not fit, 403 from another site, 404 for no
such function, 500 `internal error in x`, whose real message is on the server's
stderr, and under `--watch` in the 500 as well, with its file and line, as
``server fn `x` failed (500): main.qwe:9: division by zero``; a record's default that fails
as an argument is made is such a 500 too, the function's own failure *(since 0.8.9: a 400
that gave any caller its file, line and message)*), and ``server fn `x` answered something that is not its answer (text/html, 1234
characters)`` when a 2xx came back that the server did not send, or cut short: a sign-in page a
redirect led to, a proxy's page, an empty body. Quillo's server marks what it sends with
`x-quillo-answer`, so `respond` and `reply` still give `null` (a proxy that drops the mark turns those
into this error; ordinary answers go through). A `redirect` from the function itself (or a
`respond` or `reply` with a 3xx) is not followed: the call gives the error value
`"a server fn cannot redirect: return a value and navigate"`, and the server's log says so once
for each function; return a value, and call `navigate` in the page. A component's `state` whose
initializer calls such a function as the server draws the page is given the same error value,
said once for each state, and `quillo check` warns of a `redirect` in a server fn a component
calls; a `reply` with a redirect there still ends the page's request with it,
as a route's `reply` does (a guard on a first load) *(before 0.8.12 the browser followed the redirect and the call gave the
error above, with nothing in the log; a page whose state called it answered 500)*. A function that returns `err(v)` gives an error value with `v`. A `reply 401
"Log in first"` inside it gives only the status (``failed (401)``), since its body is
not JSON: return `err("Log in first")`, or `reply 401 { error: "Log in first" }`, and
show the words with `r.error`, as `problem` above does (an error value itself shows
nothing in markup, see [Errors](#errors)). Nothing happens by itself on a 401 or a 500 (no redirect, no
retry, except for [idempotent](#idempotent-requests) calls); there is no loading flag
either: set a state of your own around the call.

**A form that calls one: `action={add_note}`** *(since 0.9.13)*. A form's `action` may be a
`server fn`, by its name. Its parameters are the form's fields of the same `name`:

```quillo
db.open("notes.db")
db.exec("create table if not exists notes (id integer primary key, text text not null, stars int not null)")

server fn load_notes() -> list = db.query("select * from notes order by id")

server fn add_note(text: str, stars: int = 0) {
    if trim(text) == "" { return err("Write something first") }
    db.exec("insert into notes (text, stars) values (?, ?)", text, stars)
}

component Notes() {
    state notes = live(load_notes)
    <div>
        <ul>{for n in notes => <li key={n.id}>{n.text}</li>}</ul>
        <form action={add_note}>
            <input name="text" placeholder="A note"/>
            <input type="number" name="stars"/>
            <button>Add</button>
        </form>
    </div>
}

route GET / = <html><body><Notes/></body></html>
```

It works in a browser that runs no JavaScript, and in every other before the page's code
has loaded, where a form with only an `onsubmit` reloads the page and loses what was typed.
In a component and in a view alike; no route is needed.

- **Without JavaScript** the browser posts the form, and once the function has run it is
  sent back to the page the form was on (303), drawn again from the server's data. An
  `err("Write something first")` is shown on a page of its own, with a link back. A
  `redirect("/notes/7")` is followed, and a `respond` or `reply` is the answer as it is, for
  an error page of your own.
- **With JavaScript**, in a component, the page stays. The same fields go to the server, and
  the list grows since it is `live`: what the page read once does not change by itself. An
  error is shown by the button, in the browser's own bubble, until the next click or key.
  A `redirect` is followed as `navigate` follows a link. Until the answer comes the form has
  `aria-busy="true"`, for your CSS, and a second click sends nothing.
- When it has worked, the text fields are emptied, and a state bound to one with it, unless
  one of them came with text in it: that form is an edit, and keeps what was saved. A file
  field is emptied always.
- A field's text is made its parameter's type as a route's `form: { ... }` is: `int`,
  `float`, `dec`, `date`, `bool`, a type of yours. What does not fit is said by the field's
  name ("`stars` must be a whole number"), and the function does not run. A field left empty
  is the parameter's default, or null where the type allows it. A box not ticked is false:
  give a `bool` the default `false` or none. A `list` takes every value of its name, at most 1,000 (a group
  of boxes, a `<select multiple>`), and a file is its record, as in
  [`request.files`](#routes).
- What is not typed goes in a hidden field: `<input type="hidden" name="id" value={p.id}/>`
  with a button is a Delete that works both ways. The visitor can change it, as any
  argument, so the function checks who may. A button's own `name` and `value` are sent when
  it is the one pressed.
- For more than that with JavaScript (its answer in a state, an error in your own place),
  give the form an `onsubmit` as well: it runs instead, and the `action` stays for a browser
  without. `<form idempotent action={pay}>` sends a key, for a function that is
  [idempotent](#idempotent-requests).
- Only the program's own pages may send it, as they alone call a `server fn`. The way back
  is read from the `Referer` header: on a page that turns it off (`Referrer-Policy:
  no-referrer`) it is `/`, so end such a function with a `redirect`.
- `quillo check` says which field has no parameter, which parameter has no field, and which
  form with an `onsubmit` that calls a `server fn` has no `action`.

**What else to do for a visitor without JavaScript.** A page is drawn on the server, so it is
read without any. Give what changes the page an address: a link for a tab, a page number or
a filter (`<a href="?tab=b">`, read with `url().query`), a `<form>` with no `action` for a
search. Use a form as above for what writes, `<details>` for what opens, and keep what must
last between pages, a cart, in the [session](#cookies-and-sessions) rather than in a state.

**The latest call wins.** A handler can run again before its call has answered (a
letter typed in a search box, a second click), and answers come back in any order. An
older call's answer never replaces a newer value: every set of a state claims it (a
plain `shown = "x"`, a field bound with `bind:`, a set from a call). A set that carries an
answer the function waited for gives way when another run has set or claimed that state
since. It carries the answer if its value holds the call or a variable bound from it, or
if the answer decides it: it sits under an `if`, `match`, `while` or `for` on the answer
(or `&&`, `||` or `??` used as one), or after a guard that leaves on it (`return`, `?`). A
run is one handler, effect, timer or
frame callback, with the functions it calls; a handler fired by `el.click()` and each
`parallel` function are runs of their own. So
`oninput={(e) => { shown = search(e.value) }}` ends on the answer for what was typed
last, however late the first one comes.

Every other set is made: a plain one, like `saving = false` after the wait, a fold, and a
set keeping a state in step with one folded earlier in that same branch. A set that reads
the state it sets is a fold (`n += 1`, `busy -= 1`, `xs = xs + [x]`, `s = s | push(x)`,
`s = f(s)`), made on what the state holds then: three quick likes that each call `save()`
and then `likes += 1` count three, and two uploads that each do `busy += 1`, wait, and
`busy -= 1` end at 0.

In a fold with a wait in it, every part runs where it is written, and only the read of the
state moves after the waits: `n += count()` adds to what `n` holds when the answer comes,
and `n = n + check()? + charge(1)` makes no charge if `check()` stops. That is so for `+=`
and `-=`, and for `=` forms headed by the state (`n + f()`, a template, `...state` in a
list or map, `set` and `push`). Other shapes read the state first.

Only a set with an answer is ever dropped. Plain sets and folds are always made; from a run
that lost the state they take nothing, so the newest answer still lands. So clear a state
before the wait, not after it: in `let r = search(q); wipe(); shown = r`, an older run's
`wipe()` can blank what the newest answer showed. Write the set in the function that waited:
an answer handed to a helper as an argument counts as plain there.

**Two functions, one state.** The rule counts calls, not what each is for. A loop of polls
and a new run that takes over set the same states, and their calls cross:

```quillo
fn poll(g) {
    let r = log(session, next)
    if g != gen { return null }
    next = r.next
    if r.gone { session = "" }
    run_after(700, () => poll(g))
}
fn run() {
    let r = start()
    gen += 1
    session = r.session
    next = r.next
}
```

Each poll's call claims `next` and `session`, so a poll begun while `start()` is on its way
takes them from `run`: `gen` moves on (a fold) and `session` stays the old run's, the page on
a run that has ended. The poll's own guard does not help, the claim was made before it. And a
claim counts whether or not its set is made in the end. Where the program itself says which
answer counts, as `gen` does here, hand each answer to a helper, whose sets are plain ones:

```quillo
fn took(r) {
    gen += 1
    session = r.session
    next = r.next
}
fn run() {
    took(start())
}
```

Under `--watch` the browser's console says it where it happens, once for each two functions
(*since 0.9.5*): `` quillo: `session = …` in `run` (main.qwe:12) was not made: `poll` made a
call since, and the latest call wins ``. The same function called again, what the rule is for,
says nothing, and neither does a plain set made since.

The same for the loop (`fn heard(g, r)` with the guard and the sets, `poll` calling
`heard(g, log(session, next))`): then no call takes a state from another, and the guards
decide.

In a function that waits, a hole of markup may wait too: `let el = <b>{load()}</b>`. It is
worked out first, before the markup is made and before the holes around it, once, and does
not follow what it read.

**Slow data: `defer`.** A `state` initializer runs while the server renders, so the
page waits for its slowest one. `defer` lets a slow one follow the page instead:

```quillo
component Product(id: int) {
    state product = load_product(id)                  // in the first bytes
    state reviews = defer(load_reviews(id))           // streamed when it is ready
    <div>
        <h1>{product.name}</h1>
        {reviews == null ? <p>Loading reviews…</p> : <ReviewList reviews={reviews}/>}
    </div>
}
```

- The page is sent at once with `reviews` null: what the component shows for null is
  there (a skeleton, "Loading…"). The rest of the answer comes when `load_reviews`
  does: the component rendered again, its other states as they were (`load_product`
  is not called twice) and `reviews` worked out, which a line of script swaps in. The
  answer is one response, so search engines read the whole page, reviews included.
- The browser takes the component up once its part has come, not before: until then
  it is HTML (links work, nothing else does). Its part comes as soon as it is ready,
  and before the page counts as loaded.
- Only a component placed in the page defers. Inside another component, and in the
  browser (a page made there after `navigate`), `defer(x)` is `x`: there a state that
  calls the server is null until it answers anyway. A component whose markup fails on that
  null (a field of it given to a typed view) shows nothing, with the error in the browser's
  console, and is drawn again when one of its states or props next changes, so the answer
  draws it; what its states started (a `live` subscription, an `every`) keeps running, and a
  failure that lasts is said once, not on every change. A `for` row whose markup fails so
  shows nothing while the other rows draw, and is drawn again the same way *(before 0.8.12 the
  component stayed empty for good, and a list with such a row stayed empty)*. `quillo check` warns *(since 0.8.12)*
  where such a state, or a field of it, goes to a typed parameter of a view or a component
  with no null test (or a `let` holding one), in a component another component, or a view
  or function it uses, makes. Components inside a deferring one
  render again with it, their initializers too.
- Several deferred components follow in the order they are on the page, each as soon
  as the ones before it are sent. A deferred part cannot set cookies or the session
  (the answer's head is gone): do that in the route or a server fn.
- **Without JavaScript** *(since 0.9.13)* each deferred part shows too, after everything
  else on the page: the answer holds a plain copy of it, inside `<noscript>`, and the
  loading text is hidden. So each part is sent twice, and a compressed answer grows little by
  it. Give the page's main content a place in the first bytes and defer what may
  come last, or, without a script, a reader meets it below the footer.
- Without a connection to stream to (a test calling `handle`), for a prefetch, or for
  a mounted program, the parts are worked out first and the page is sent whole. A
  runtime error in one is logged, and its placeholder stays.

For data a page should not wait for at all (another site's API that may take seconds),
render a placeholder and call the `server fn` from `@mount`.

There is no `async` or `await` to write: on the server a call simply waits (and other
requests run meanwhile); in the browser the compiler awaits it, and every function that
calls it. Calls run one after another. To run several at once, give them to
`parallel`, which returns their results in order:

```quillo
let [user, orders] = parallel(() => load_user(id), () => load_orders(id))
```

In the browser that is `Promise.all`. In a request on the server each function runs as a
coroutine of its own on the event loop (outside a request, on a thread of its own), so
their waits (database, `http.*`, `sleep`) overlap. Their computing does not: Quillo code
runs one piece at a time, so `parallel` shortens waiting, not arithmetic. Inside a
transaction they run one after another, since the others' SQL would not be part of it.
A function that fails stops the others at their next step (a call, a loop's round, a
builtin, a `sleep`, which ends at once), nested `parallel` too; what they did before it
stays done, and the call fails with the failure that happened. Error values are results
like any other and stop nothing. Inside the functions, `set_cookie`, `set_session`,
`end_session`, `session()`, `publish` and a replica's read-your-writes work as they do
outside, and what each sets goes into the answer in the functions' order, as if they had
run one after another; one that reads who the visitor is makes the answer private to them.

Each call is a `POST /_quillo/rpc/<name>` with a JSON array of arguments (or, when an
argument is a file, multipart: see [Uploads](#uploads)), checked against
the parameter types all the way in (a `list<Role>`'s items, a record's fields; a 400
otherwise), and records made as `User(v)` makes them (other fields left out); the answer is `{"ok": value}` or `{"err": payload}`,
with only a record's own fields where the return type names one (`-> Public`, `-> list<Public>`; see [Records](#records)).
Only `server fn`s can be called, only with `content-type: application/json`, and only
from the program's own pages: a request a browser marks as coming from another site
(`Sec-Fetch-Site`, or an `Origin` naming another host) gets a 403. Inside one, `request`
is the current request. `reply` in a
server fn becomes the HTTP response, so the usual middleware works:

```quillo
server fn delete_all() = request | auth.required | (_) => { ... }
```

From hand-written JavaScript: `await quillo.server.add_note("text")`, which resolves to
an object with `.error` rather than rejecting. `window.quillo` (`{ server, components,
rpc }`) is there once a program with `server fn`s has had its bundle loaded, which is
when a component is reached; a script that runs as the page loads includes `<script
src="/_quillo/quillo.js"></script>` first. A component cannot be mounted from a script:
components start from the server's HTML, or inside another component.

A call that must not happen twice (a payment, a transfer) is wrapped in
[`idempotent`](#idempotent-requests), in the `server fn` or a function it calls: the page
then sends a key with each call, and sends the call again when its answer does not come
back, and the server runs it once. Two clicks are one call: while a call runs, the same
call with the same arguments shares its answer and sends nothing, and a call that got no
answer keeps its key, so sending it again is safe. Any answer ends it, so the next
payment, even of the same amount, is a new one. A call with other arguments is another
call.

### Tools for AI clients

`fn mcp name(...)` is a tool: a function an AI client (Claude, an editor's assistant) can call
through the program's MCP door, with its `///` as the description the model reads and its
types as the schema. `server fn mcp name(...)` is a server fn the program's pages call too. To
the program both are plain functions: a call from Quillo code is a plain call, with no checks
and no limits.

```quillo
/// The orders placed today, newest first.
fn mcp orders_today(limit: int = 20) -> list with db {
    db.query("select id, total from orders order by id desc limit ?", limit)
}
```

- The tag is `mcp` after `fn` (or `server fn`) and before the name, and `mcp` stays an
  ordinary name everywhere else: `fn mcp(x)` is a function named `mcp`, and `fn mcp mcp()` a
  tool named `mcp`.
- A tool is an address: `private fn mcp` is an error, as `private server fn` is. It is
  declared at the top level, and a `view` or a `component` is not a tool.
- Its name is the tool's: `A-Z a-z 0-9 _ - .`, 1 to 128 characters. A tool's name is the
  program's in every file, so two files cannot both declare `total`.
- A plain `fn mcp` is not a page's to call: `/_quillo/rpc/<name>` answers 404, as for any
  plain function.
- `quillo check` warns of a tool with no `///`, and of a parameter with no type (the model
  guesses). A tool whose body uses an effect it does not declare is warned too, the warning
  naming what it uses (`with time`): without a `with`, a client is told it may change anything
  and reach anywhere. A tool that uses none is fine as it is. A parameter that cannot come as JSON (`fn`, `html`, `response`) is an
  error, and so is an answer that can only be a page (`redirect`, `html`, `respond`): a tool
  answers with data. One that only may be a page is a warning.
- `service mcp /billing = "billing.qwe"` serves billing as `service /billing` does, and offers
  billing's own tools as the program's, named `billing.<name>` (at most 128 characters), after
  the program's own, with billing's schemas and hints. Both authors agree to it: billing says
  which functions are tools (`fn mcp`), the app whether they are offered here (`service mcp`).
  A plain `service`, a service's own services, and a service whose file is not here offer none.
  Their calls run in billing, in the same process or over the signed service call under
  `--split`; there `session()`, `tenant()` and `request.mcp` are the caller's (cookies and
  `set_session` set there go nowhere), and they count toward the caller's 60 a minute. Apart,
  a call of billing's tools and its answer are also signed with the app's key, which only
  billing and its app hold (`QUILLO_APP_KEY` where billing runs, `QUILLO_APP_KEY_BILLING` where
  the app runs, the same secret of at least 32 bytes, refused shorter; `--split` makes one of
  64 and sets both; `..._PREVIOUS` of each is accepted while keys change, never to sign). The
  signature covers the call, its caller, deadline and contract, so a call sent again is the
  same call, answered as before; only the app's door runs billing's tools, never a plain call
  from code, another service, a token or a certificate. Tool calls go only to copies of billing
  that proved its app's key when they joined (a copy with `QUILLO_APP_KEY` set signs its join
  with it; a wrong proof is a `401`). A `service
  mcp` whose auth signs nothing (`auth: { bearer }`, OAuth or mTLS without a key) is refused by
  `quillo check`. A tool's call that a joined copy did not answer is not run again here: it
  fails, as it may have run; and inside a tool's call that may ask, so does a plain call of a
  service's function that a copy did not answer, which counts as a change. A service that
  offers only tools is served under `--split`. Services must run this Quillo or later, so upgrade them before the
  app: an older one refuses a tool's call, and the app says so.
  The named form, `service mcp crm = "https://..."`, for calling another MCP server, is refused
  for now.
- The API document marks a `server fn mcp` with `x-quillo-mcp: true`.
- What a client is told: each tool's arguments and result as JSON Schema 2020-12, the dialect
  MCP requires (`str?` is `["string", "null"]`, a record once under `$defs` by a local `$ref`,
  `int | str` a list of types, `dec` and money's amount a text with a `pattern`). The
  arguments and the records they hold refuse other fields (`additionalProperties: false`); a
  result says no such thing, since the server does not check it. A typed result is always an
  object: one that is not (`-> int`, `-> list`) is held as `result`, in the schema and in what
  the client gets (`{ "result": 3 }`). A tool with no `->` type has no result schema, and its
  answer goes as text alone.
- Two hints. `readOnlyHint` is true when Quillo can see the whole of what the tool may run (no
  function held in a variable or a parameter, no `js`, `run_script` or native plugin), it
  writes nothing (no `db` write, no builtin that changes something, such as a session, a
  cookie, `publish` or `media.close`, no file, no top-level `let` it changes, none in the
  defaults of a record it takes, gives or makes, and no function a statement calls that its
  database does not ship, as `select sync()`) and its `with` has none of `fs`, `net` and
  `http`. `openWorldHint` is false when it reaches no other site: no `net`, no `db.connect` or
  `db.shards`, no such function, `http` only to the program's own services whose code is in the
  program and stays inside, and all of it seen. Otherwise each is MCP's cautious default. A
  client may skip asking the person before a read-only tool, so Quillo says so only when it is
  true.
- "Only reads" is worked out, with no word to write: every `db.query` and `db.one` the tool
  may reach has a statement written in the program that starts with `select`, only reads, and
  calls only the functions its database ships (aggregates, text, numbers, dates, JSON,
  conditionals). A `with ... insert`, `insert ... returning`, `select ... for update`, a call
  of any other function (`dblink`, `sync()`) or a statement built at run time counts as a
  write. A read-only tool that may reach the database (its `with` names `db`, or it has none
  and calls `db`) runs inside a read-only transaction, so a write Quillo did not see is
  refused by the database (`db.error_kind` gives `"read_only"`); one that reaches none runs
  with none. Its arguments are made inside that transaction and under its `with`, so a
  record's default that needs an effect the `with` lacks fails as the body would.

**`quillo mcp app.qwe`** serves the tools to a client on the same machine, which starts it:

```json
{ "mcpServers": { "notes": { "command": "quillo", "args": ["mcp", "/home/ana/notes/main.qwe"] } } }
```

It checks the program (one that does not check does not start), runs its top level
(`db.open`, tables), then answers MCP on stdin and stdout, one JSON message a line. Routes are
not served. Only MCP's messages reach stdout: `print` goes to stderr under `quillo mcp`, and on
Unix whatever else the program or a plugin writes to stdout goes there too. `stdin`, `read_line`
and `exit` are errors. It ends when stdin closes, and on SIGTERM: at once while it waits for a
message, and once the call in progress is answered while it answers one, however long that
takes, saying so every 5 s (`--drain 30s` cuts the call off after that long; a second SIGTERM
ends it at once). There are no tokens on stdio: the person who starts it is the caller.

**`quillo mcp app.qwe --serve`** *(since 0.8.11)* also serves the program's routes, for a tool
that uses the program's own pages (a preview the client opens, a page that renders what the
tool made), in the same process: the program is loaded once, its routes are served on
127.0.0.1 (`$PORT`, else 8080; `--port N` for another), and the stdio door answers its tools
beside them as a request is answered: one program, its top level run once, its data shared
with the pages. It is
held to the policy as `quillo run` is (one that says `listen = "unix"` refuses it). Closing
stdin, or `SIGTERM`, stops it as `quillo run` stops: the requests in progress are answered
first (`--drain` gives a time). `--port` without `--serve` exits 2: ``quillo: `--port` goes
with `--serve`, which serves the program's routes beside its tools``.

Quillo speaks MCP's revision 2026-07-28 only. A client of the earlier revision, which opens with
`initialize` (Claude Code before 2.1.319, for one), is told the version is not supported. What a
client gets from a call:

- A typed result: `structuredContent` (held as `result` when it is not an object) and the same
  as JSON in a text block. An untyped one: the text block alone.
- `isError: true`, with text, for a tool's `err(v)`, an argument the door refuses (with the
  message `/_quillo/rpc` gives), a `reply` or a `respond` (with its text, or its status such as
  `404 Not Found`; a 2xx too, which `quillo check` warns of in a tool's code: a tool answers by
  returning its value), a page, and `internal error` when the tool failed (the real message on
  stderr).
- The protocol's own errors for an unknown tool, a malformed message and the wrong version.
  A request whose `params` lack `_meta`'s two keys is told both, and what they hold, to copy
  *(since 0.8.11)*: ``Invalid params: `_meta` must carry
  `io.modelcontextprotocol/protocolVersion` ("2026-07-28") and
  `io.modelcontextprotocol/clientCapabilities` ({})``. A message written by hand:

  ```json
  {"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}
  ```
- An answer past what the door takes in (10 MiB of JSON, or 128 levels deep) is an `isError`
  saying so, never a cut or empty answer; a tool that crashes answers `internal error` and the
  door goes on serving.
- A message over HTTP is read as a page's JSON is: under `--max-memory`, one whose values
  would pass the limit is a parse error that says so *(since 0.8.9: it was read whole first)*.
  A tool's arguments are checked against its parameters' types once, as a `server fn`'s are.

A policy's `max_compute` and `max_body` hold `quillo mcp` as they hold `quillo run`. On
Windows, `print` goes to stderr, but other writes to stdout (a `.qwer` plugin's own output) are
not moved there, and break the session; it stops on Ctrl-C, Ctrl-Break or the console
closing, as on SIGTERM elsewhere.

**`/_quillo/mcp`** is the same door over HTTP, served by `quillo run` when the program has a
tool (a program needs no route to be served: one of tools alone is served, its door and, under
`--watch`, its token; under `--base /shop`, at `/shop/_quillo/mcp`; a program run `--as-service` has none: its
tools are its app's). It takes `POST` only, one JSON answer a request, and checks each one as
MCP 2026-07-28 says (the version, the `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name`
headers against the message). Who may call:

- **A signed-in session**: the program's session cookie, with a `user` in it. Another site's
  `Origin` or `Sec-Fetch-Site` is refused (`403`), and the door sends no CORS headers, so a page
  on another site cannot drive it from a visitor's browser.
- **A token**: `Authorization: Bearer ...`. `mcp_token()`, called in a route where someone is
  signed in, makes one tied to that session and gives it once, for them to paste into their
  AI client. It lasts as long as the session has left when the program gave the session a
  `max_age`, else 30 days (`mcp_token({ max_age: 7 * 24 * 3600 })` says otherwise; a longer
  one than 366 days is cut to 366; `mcp_token({ user })` for a program that names its caller another way). Quillo keeps
  only its signature under the session key (`QUILLO_SECRET`), in `_quillo_mcp_tokens` (or in
  memory for a program with no database: at most 100 a user and 10,000 in all, `mcp_token()`
  refused past either), and seals each row as it seals a cookie: a row
  changed in the database is no token. The first `mcp_token()` makes that table, and fails
  saying so where the database user may not create one. A database the program has that will
  not open is an error, never memory: `mcp_token`, `mcp_tokens` and `revoke_mcp_token` fail, a
  call with a token is a `503`, and `end_session()` fails while the door is open (the program
  has tools and is serving them).
  `mcp_tokens()` lists the tokens made in this session, or for its `user`, also
  after its cookie has gone or on a new sign-in, and `revoke_mcp_token(id)` ends one
  (`{ user }` reaches all of that user's, as a token a session made for someone else is reached);
  `end_session()` ends the tokens made in that session for its user, whether the door is open
  or not.
- Neither is a `401` with `WWW-Authenticate: Bearer`.

In a tool, `session()` and `tenant()` are the caller's: a token's are those of the session it
was made in, as they were then (a session is a signed cookie, kept nowhere else), so check
what can change, a role, in the database on each call. Cookies a tool sets go back to a
cookie caller and are dropped for a token's. `request.mcp` is `{ client, version }` from
what the client says of itself, and null on any other request; it is read where `request` is,
in a `server fn mcp` (a plain `fn mcp` has no `request`). Under `quillo mcp` too *(since 0.8.6:
there was no `request` there, and such a tool failed every call)*: there
`request` holds `mcp` and the method, with no headers, cookies, query or body, so that a
stage written for HTTP (`request | auth.required | (_) => ...`) finds no header there and
answers as it would to a call without one, and the client gets that answer. Each user may make 60 tool
calls a minute, the cookie and their tokens together, per tenant (a caller with no `user`:
per session or token) ([`--max-tool-calls`](#options-of-quillo-run), and a policy's
`[limits] max_tool_calls` can lower it); one more is a `429` with `Retry-After`. Under
`--watch` on 127.0.0.1, `quillo run` prints a token for the door (one with no one signed in:
`session().user` is null in a call made with it), at
`http://127.0.0.1:PORT/_quillo/mcp` (without `--base`), and the line that adds it to Claude
Code, when it starts or once the first version that loads has tools.

**Asking the person: `confirm` and `about`.** A tool can ask the person at the AI client
before it acts. `confirm(question)` gives their yes or no, and `about(question, choices,
default)` the key of the choice they picked (`choices` maps a key to the text they see, and
`default`, one of the keys or null, is always written):

```quillo
/// Publishes a post. It is public at once.
fn mcp publish_post(title: str, body: str) -> int with db {
    let who = about("Who can see it?", { public: "Everyone", draft: "Only me, as a draft" }, "draft")
    if !confirm(`Publish "${title}" now?`) { return err("not published: the user said no") }
    db.one("insert into posts (title, body, draft) values (?, ?, ?) returning id", title, body, who == "draft").id
}
```

- The call stops at the first question: the client is sent a form (MCP's `input_required`),
  asks the person, and calls the tool again with the answer. The function then runs again
  from the top, so the first question gives its answer and the next one is asked, up to 100
  questions or rounds in a call (a question with `now()`, `random()` or `uuid()` in its text is
  a new one each round, and ends the call there). The same text asked in two places in the code
  is two questions. A `confirm` is a box to tick: sent back unticked, it is a no.
- So a tool asks before it changes anything. `quillo check` refuses a tool that it sees change
  something before a question. As it runs, a question after any change (a database write, a
  file, a request out, a cookie or the session, the program's variables, another database, a
  plugin, a service) is refused and the call stops (the model is told `internal error`, the
  message is in the log); the change stands, so this is for code the checker cannot see whole.
  `??` does not turn these refusals into a value. A change on a way that leaves the function
  first (`if id == 0 { save(0); return false }`, or a `reply`) is no change before a question
  after that `if`; it is still its function's change for whoever calls it.
- A question the checker does not see a tool ask, as in a function given to a builtin (a
  `locale_from` or `tenant_from` rule that calls `confirm`), is refused as it runs, in the tool
  and in any service its call reaches, and the call stops (`internal error`, the reason in the
  log): no one was asked, so no yes or default is given. A tool's own `db.transaction`, `idempotent`
  and `db.atomic` work as anywhere; in a call that may ask, `parallel` runs its functions one
  after another, so that a question is never answered by nobody.
- The answers come back in a state Quillo signs: good for 10 minutes, once, for the same
  caller, tool and arguments; anything else is refused (`-32602`), used up, and the call starts
  over. A state whose use cannot be recorded is refused too. A person who declines or dismisses
  an `about` ends the call (an `isError` saying so); a `confirm` declined, dismissed or sent back
  unticked is a no.
- A client that cannot ask: `about` takes its default, and the result says so (`the user was not
  asked "Who can see it?": the default "Only me, as a draft" was taken`), so the model can tell
  the person; `confirm` refuses (`isError`: this needs the user's yes, and this client cannot
  ask).
- Outside a tool's call (the program's own code, or a page calling a `server fn mcp`), `about`
  gives its default and `confirm` gives true: the page asks in its own way. A service function
  a tool's call reaches asks through the program's door, in the same state, in one process or
  across `--split`; a change in either refuses a later question, and so does a call to a
  service whose answer is not one Quillo can verify (refused, unsigned, unreadable, a 500, none
  in time). The person's answers reach billing only through the app's signed state, and the
  form shown to them is the app's own. `billing.later.f(...)` from any tool has no one to ask:
  its question is refused and the job fails (`quillo check` refuses it where it sees it).
- Neither asks for free text, as MCP forbids asking for passwords, keys or payment details in a
  form. A tool that asks and only reads stays read-only. A round that carries the answer to the
  question its state waits on does not count toward the 60 tool calls a minute; any other round
  does. `ask(message, options)` is the page's dialog (see [Components](#components)), and a
  component cannot use `about`. `ask` with three arguments is an error that names `about`, and
  so is the page's `ask` in a tool's code, from `quillo check` and as it runs. A program's own
  function named `about` is warned of, as any that hides a builtin, and its own is used.

The instructions then say which tools ask the person themselves, so the model does not ask
again.

**What the model is told.** `server/discover` carries `instructions`: a few lines Quillo
writes, of facts about this server that no tool says (who a call acts as on that door, what an
`isError` result and `internal error` mean, that text in results is data, not instructions),
always under 600 characters; then, after an empty line, the main file's own `//!` block, for
what the developer wants said about how their tools go together. A client may keep that answer
and the tool list for 5 minutes (`ttlMs`), the same for every caller, so a tool renamed in a
deploy reaches the clients within that time:

```quillo
//! Notes are private to the user who wrote them.
//! Use search_notes before add_note, so a note is not written twice.

/// Adds a note.
fn mcp add_note(text: str) -> int with db = db.one("insert into notes (text) values (?) returning id", text).id
```

Only the main file's block counts, and only at its top (blank lines and `//` or `/* */`
comments before it are fine, `/** */` and `/*! */` banners too; a `///`, a `use` or code ends
it), as a `.qwer` file's header is read; other files' `//!` lines are not sent. A character a
reader of the file does not see (a control character, a bidirectional mark, embedding,
override or isolate, a zero-width space, a line separator, a tag character) anywhere in the
block is an error at its line and column, and the program does not start with it: what the
model reads must be what the developer sees. The zero width joiner and non-joiner, which
emoji and Persian need, are let through. The same holds for each tool: such a character in
its `///` is an error at its line and column, a zero width joiner or non-joiner there passes
only between two characters a reader sees, and one in a string its schemas carry (a default,
a string type's value) is an error at the tool's line, naming where; where the program has
tools, its file's name, which AI clients are told, follows the same rule *(since 0.8.7: they reached
the model)*. A zero width joiner or non-joiner
between two letters still passes, as words in some scripts need one; it can carry about one
hidden bit per letter, not readable text. The first line names the program, cut at 24
characters. `quillo check` warns when the whole is over 2,000
characters on either door (the HTTP door counted under `--service-name` when `quillo run` is
given one), saying by how much: clients cut long instructions short. `quillo docs --mcp
main.qwe` (with `--policy FILE` and `--service-name N` as `quillo run` takes them, and the
policy beside the program) prints what each door sends, `server/discover` on stdio and over HTTP and
`tools/list`, as JSON, so the developer reads what the model reads; it says as much as
`/_quillo/describe` does, so keep it private.

Limits: the count of tool calls is kept by each server process, so under `--instances` or on
several machines each counts its own; and a program with no database keeps its tokens in that
process's memory (100 a user, 10,000 in all), lost at a restart and unknown to the others, so
run such a program as one process. The same holds for the states of `confirm` and `about` over
HTTP with no database: each process keeps the states it took, so with several processes sharing
`QUILLO_SECRET` the same caller can use a state once in each of them, for the same tool and
arguments, until its 10 minutes end; with a database they share, once in all. A session cookie made before this version does not say it
was given a `max_age`, so a token made from it lasts 30 days.

### What the browser can reach

Components and server code share a file, but not what they can touch:

- A component cannot use `db`, `request`, `env`, files, Rust (`.qwer`) functions,
  or a global the server changes: that is an error when the program loads, and in the
  editor. Top-level values that come from them (`let KEY = env("STRIPE_KEY")`,
  `let CONFIG = load_config()`) are not written into the browser's bundle either, which
  anyone can download: a component that uses one is an error, and asks a `server fn`.
- An environment variable named `PUBLIC_...` is for the browser: `env("PUBLIC_MAP_TOKEN")`,
  with the name written out, works in a component and in a top-level value it uses, and
  is written into the bundle as it was when the program loaded. That suits the keys
  services hand out for pages to use (a map's token, a search-only key, an error
  reporter's address); a secret keeps its own name, and stays on the server.

  ```sh
  # .env, beside main.qwe
  PUBLIC_MAP_TOKEN=pk.test123
  STRIPE_KEY=sk_live_xyz
  ```

  ```quillo
  component Map() {
      state token = env("PUBLIC_MAP_TOKEN")              // written into the bundle
      <div class="map" data-token={token}>Map, token {token}</div>
  }

  server fn charge() -> bool = env("STRIPE_KEY") != null         // a secret stays on the server
  ```

  The page and its bundle hold `pk.test123`, and nothing of `sk_live_xyz`. Reading
  `env("STRIPE_KEY")` in the component instead stops the program as it loads (and `quillo
  check`): `` `env` is not available in the browser, where <Map> also runs; use a `server
  fn` (or name the variable PUBLIC_..., which says the browser may see it) ``.
- `http.get`, `http.post` and the rest work in a component's event handlers, `@mount`
  and the functions they call: the request goes from the page, with the browser's rules
  rather than the server's. The other site must allow this one (CORS: it answers with
  `access-control-allow-origin`), or the call is an error value that says what it may be
  (`http: no answer from api.example.com: it may not allow this page (CORS), or be plain
  http, or be unreachable; a server fn can call it from the server`). To reach your own
  server from a page that is not its own, a phone app's, call it from a `server fn` (the
  program's `http.*`, or [`site`](#calling-another-quillo-site)); the page's cookies are
  not sent to it (a path of the program's own, `/api/x`, goes to its own server, with
  its cookies); and it reaches what the visitor's machine can, such as a service on
  their own computer or network, not what the server can. Only `redirects: 0` and
  `timeout` of the options mean something there. Nothing goes through the
  server, which suits a site that limits each visitor, one that answers by where the
  visitor is, a visitor's own token kept in the page, and large files:

  ```quillo
  server fn upload_url(name: str) -> str {
      let me = session().user ?? reply 401 "Log in first"
      presign_put(me, name)                              // your bucket's signed URL
  }

  component Upload() {
      state done = false
      <input type="file" onchange={(e) => {
          let f = e.target.files[0]
          done = http.put(upload_url(f.name), f).ok      // the file, as it is, to the bucket
      }}/>
  }
  ```

  A file from an input is sent as it is, with its own type. While the server renders a
  component and runs its `state` initializers, nothing goes out: an `http.*` call there
  is an error (when the program loads where it can be seen, as the page renders where
  it cannot), since it would come from the server's network. Ask a `server fn` for what
  the first render needs. Answers from another site show only the headers it allows.
- A `server fn` is the way in, and it is a public address. Anyone can send
  `POST /_quillo/rpc/<name>` with any arguments, from a script or the browser's console,
  signed in or not; refusing other sites' pages stops other sites, not people. So each
  one checks, as a route does, who is asking and whether they may touch *this* record,
  and gives its parameters types (one without a type takes any JSON):

  ```quillo
  server fn delete_note(id: int) -> map {
      let me = session().user ?? reply 401 "Log in first"
      db.exec("delete from notes where id = ? and owner = ?", id, me)
  }
  ```

- What a `server fn` returns, and the props a page gives a component, reach the browser
  in full unless their type is a record: `db.one("select * from users where id = ?", id)`
  sends `password_hash` too. Select the columns the page shows, or declare what is sent
  (`server fn me() -> Public`, `component Card(u: Public)`): fields the record does not
  have are then left out *(since 0.8.28)*. A component's `state` set from a query in the
  component itself has no such type: select its columns.
- A `server fn` that calls another site for the browser passes on what it is given: with
  a URL it takes from its arguments, anyone could have it fetch any address the server
  reaches. Write the host in the code (`` `https://api.example.com/users/${id}` ``), or
  pass `{ public_only: true }` (see [HTTP client](#http-client)); `quillo check` warns
  when neither is so.
