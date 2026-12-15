# Status

What the project does today, the decisions that shape it and the reason for
each, and what is still missing. It states no counts that would go stale:
every number comes from a command in [How to check](#how-to-check).

## Where it stands

| Area | State |
| --- | --- |
| Behaviour catalog | Every partition of every catalogued contract is either bound to a differential probe or out of the preserved scope with a recorded decision. None is pending. |
| Unit suite | No pending failure. Every failing test is an [accepted debt](#accepted-debts), and the gate checks each one on every run. |
| Differential corpus | Passes in full with required visual comparison. The only differences from the reference are the [registered divergences](#deliberate-differences-from-docxtpl). |
| Probes | One differential probe per partition, with the reference's observation recorded next to it. |
| API matrix | Every symbol of the inventory is mapped. Every requirement is qualified except `rendering.word_and_real_documents` (see [What is missing](#what-is-missing)). |
| Platforms | Linux arm64 and x86_64, CPython 3.11 and 3.12: the four targets declared in `deployment_targets`, each with a machine-checked installation report. |
| Distribution | A `linux` wheel that links the system libxml2, and a portable `manylinux_2_28` wheel with libxml2 bundled. |

## Native PDF range links (0.2.2)

`PdfOptions::range_links` forwards generic bookmark ranges to the converter.
`place_relative_markers` restores a lost bookmark at a character offset before
a surviving one. Focused coverage is in `crates/docxtpl-pdf/tests/convert.rs`
and `crates/docxtpl-markers/tests/anchors.rs`; run
`cargo test -p docxtpl-markers -p docxtpl-pdf --release --locked`.
The converter is pinned to release `v0.23.0-talisman.1`, which contains the
range-link API and the picture and part options `PdfOptions` forwards
(`picture_resolution`, `draft_pictures`, `picture_cache`, `part_cache`). The committed lockfile lets CI exercise it without a local
path override. Body/cell text, inline pictures and floating pictures are
supported, each floating picture with its own rectangle; headers, footers,
notes, list labels and rotated text-box geometry remain outside coverage. This feature does not claim PDF layout parity with Word.

## Package reading and saving (0.4.0)

A package keeps the archive it was loaded from. Its members stay compressed
until something reads them, and saving raw-copies every member that was never
replaced. A rendered document therefore has the same members, in the same
order and with the same contents, as before 0.4.0. Only the ZIP container
differs: untouched members keep the template's compressed bytes instead of
being compressed again. `render_document_package` and the `*_in` marker
operations let a host keep one package in memory across its steps and save
it once. Tests: `package.rs` and `template.rs` in the engine fork,
`crates/docxtpl-markers/tests/anchors.rs`, and the tests of
`crates/docxtpl-wasm/src/lib.rs` and `abi.rs`.

Decision: a member's CRC-32 and size are checked when it is first read, not
when the package opens. This is what lets an unread member (an embedded font,
a picture) skip inflation altogether. What is checked:
- the central directory, when the package opens;
- a member, on its first read. A damaged member reads as empty through `get`
  and as an error through `try_get`, and the next save fails;
- every member a non-raw-copying writer streams (`to_bytes_opc`);
- every member, when `verify` is called.

What is not checked: on a package opened in memory (`Package::from_bytes`,
`render_document_package`, the `*_in` marker operations), a member that is
never read and never replaced. It is raw-copied with its original bytes and
CRC-32, so whatever reads the output finds the damage (any ZIP reader that
checks CRCs). The entry points that take a document as bytes and render it
(`render`/`docxtpl_render`, `render_document`, `render_subdocument`), the host
core and the Python binding call `verify` when they open the document, so a
damaged member fails there, as it did when every member was read at load
(test: `byte_entry_points_reject_a_damaged_member`). The byte versions of the
marker operations do not: they take documents the engine wrote.

## How to check

```bash
# the whole suite, then the gate on the accepted debts: it rejects a new
# failure, a failure that changed kind, and a debt that started to pass
PYTHONPATH=tests:python python -m unittest discover -s tests -v > suite.log 2>&1
python scripts/check_known_failures.py suite.log

# the product with the reference uninstalled
PYTHONPATH=tests:python python scripts/run_product_tests.py

# the whole differential corpus with visual comparison
# (--jobs N evaluates N cases at a time: same verdict, no timings)
python -m paritylab.cli --suite all --visual required --jobs 6 --out artifacts/parity

# while iterating: only what did not pass in the previous report
# (the report is marked partial and qualifies no revision)
python -m paritylab.cli --suite all --visual required --jobs 6 \
  --rerun-from artifacts/parity/report.json --out artifacts/parity-rerun

# the two gates of the contract
python scripts/compatibility_matrix.py --check
python scripts/spec_test_coverage.py --check
```

The platform requirement takes one installation report per declared target,
produced inside that target from a clean checkout of the revision under test:

```bash
scripts/qualify_deployment_target.sh 3.12 reports/linux-x86_64-cp312.json
```

The four reports enter the matrix together:

```bash
python scripts/compatibility_matrix.py --check \
  --deployment-report reports/linux-x86_64-cp311.json \
  --deployment-report reports/linux-x86_64-cp312.json \
  --deployment-report reports/linux-aarch64-cp311.json \
  --deployment-report reports/linux-aarch64-cp312.json
```

CI qualifies every change this way: the `deployment-target` job of
[`ci.yml`](../.github/workflows/ci.yml) runs the script on a runner of each
target's architecture, and the `contract` job runs the two gates over those
reports and the merged 3.12 corpus. On CPython 3.11
the accepted-debt map does not apply as such (it is calibrated on 3.12): the
check is that no test fails there that does not fail on 3.12, which is what
`scripts/check_known_failures.py` enforces for a log of another version.

## Decisions

These hold for every change. Each one exists to keep a claim of compatibility
from being weaker than it looks.

- **Explicit failure, never a fallback.** An unsupported feature raises
  `UnsupportedFeature`. No path falls back to `docxtpl.DocxTemplate.render` or
  to a Jinja2 render, so a passing render is always the engine's render.
- **Evidence belongs to one revision.** A report from another revision, two
  reports for one target and a report for an undeclared target are issues of
  the matrix: they would claim evidence that does not exist. A target without
  a report stays `unverified` rather than failing, because one workstation or
  one CI leg can only prove its own platform.
- **A divergence is exact.** A case counts as a registered divergence only when
  it differs exactly as declared in `python/paritylab/divergences.py`; any
  other difference is a gap. A divergence never qualifies a requirement.
- **The checker is not weakened to pass.** A change of scope needs a recorded
  decision; a change to a comparator or a gate needs a mutation test showing
  what it catches. A test that covers changed code is neither adapted nor
  skipped: the engine is what gets corrected.
- **Internal pipeline steps** (`fix_tables`, `map_tree`, `build_xml` and the
  other steps of `DocxTemplate` and `SubdocComposer`): what is preserved is
  *that* an invalid argument raises, not which error. Their other partitions
  are out of scope, each with its decision, because they describe docxtpl's
  implementation rather than its contract.
- **What differential probes do not measure.** Performance, native ownership
  and installation are properties of the package, not behaviours a template
  shows. Their partitions point at what measures them: the per-workload
  regression budget, the native-execution audits and the installation reports
  of the declared targets.
- **Inventory scope.** The API of docxtpl and the public part of Jinja2. The
  Jinja2 compiler is out, since the engine replaces it; bytecode caches are
  refused; of python-docx, lxml and docxcompose only the classes this package
  hands out are in, because the rest of their API is theirs.
- **Vendored forks** (`vendor/minijinja`, `vendor/docxtplrs`, `vendor/zlib-rs`):
  every local change is described in the fork's `FORK.md` and recorded by
  hash in its `UPSTREAM.json`, so a reader can tell upstream code from ours
  and `scripts/check_vendor.py` can reject an unrecorded change.

## Deliberate differences from docxtpl

Three behaviours of the reference are not reproduced, because reproducing
them would damage the document. Each one is pinned by a test that renders
with both engines and asserts both results.

| Behaviour | docxtpl | Here | Why | Pinned by |
| --- | --- | --- | --- | --- |
| `-%}` merging with the next text | Deletes the markup up to the next `<w:t`, and its pattern also stops at `<w:tabs>`, `<w:tbl>`, `<w:tr>` and `<w:tc>` | Never deletes across a table, row or cell boundary, nor tab stops | Deleting that markup leaves the document structure unbalanced | `tests/test_deliberate_differences.py` |
| Ill-formed text in the body (a stray `&` or `<`, entities after the first error) | libxml2's recovery drops it | Kept | Losing the user's content is worse than differing from the reference | `tests/test_deliberate_differences.py`; corpus case `protocol/unescaped_body_recovery` |
| `w:nsid` of a copied list | Drawn from Python's `random` in docxcompose | Derived from the list definition | The same input yields the same bytes | `tests/test_native_deferred_marker.py`; corpus case `protocol/composer_add_numberings` |

### RichText where Jinja2 raises

In the browser engine, `RichText|length` gives 0 and `'x' in rich_text`
gives false; Jinja2 raises `TypeError` for both, as a docxtpl `RichText` has
no length and no containment. They follow the engine's existing rules for any
value that cannot be iterated and for any plain object. No render that
succeeds under Jinja2 depends on either. Everything else a template does with
a `RichText` matches Jinja2 with docxtpl's object, with and without autoescape;
`cargo test -p docxtpl-wasm --release --locked richtext` pins both the
matching cases and these two.

### Namespace binding limit

The namespace-aware XML readers keep quick-xml 0.42's default limit of 128
simultaneous namespace bindings, excluding the built-in `xml` and `xmlns`
bindings. Declarations inherited from ancestors count toward the limit;
bindings leave scope when their element closes. Exceeding the limit rejects
the document instead of allowing unbounded namespace allocation
(RUSTSEC-2026-0195). This is a deliberate security boundary: the previous
quick-xml 0.36 readers had no such limit. It does not change the public ABI.

`cargo test -p docxtpl-markers --release --locked namespace_bindings` checks
the boundary at 128 and 129 bindings, including inherited and closed scopes.
`tests/test_deliberate_differences.py` renders documents at both sizes with
both engines: docxtpl accepts both, while this engine accepts 128 and rejects
129.

## API differences

The classes are this package's own and docxtpl is not a dependency. What that
changes for code written against docxtpl, and why, is in
[API.md](API.md#divergences).

## Accepted debts

An accepted debt is a difference kept on purpose. It is not a tolerance: the
test keeps failing, always the same way, and
`scripts/check_known_failures.py` rejects a run in which the failure changes
kind, a new one appears, or a debt starts to pass without a decision. The
tests and their causes are listed in
[`compatibility/known_failures.json`](../compatibility/known_failures.json).

Almost all share one root: templates run in a native VM, not as Python code
generated by Jinja. Code that inspects the generated code, the code object of a
coroutine, reference counts or CPython frames sees something else, and
reproducing it would mean generating Python code, which is what the engine
exists to avoid.

| Cause | Why it is accepted | Contracts |
| --- | --- | --- |
| `async_throw_protocol` | `send`, `throw` and `close` on an async render do not delegate as the reference does: async generator hooks, the per-layer warnings of three-argument `throw`, reentrancy checks and unraisable-exception reporting. The native render is one coroutine, not a stack of generators. | `jinja.async.callback` |
| `cpython_specialization_error` | The text of the `SystemError` raised for an invalid escape result depends on the specialisation of the call site and on CPython's profiling state; the native engine reports the unspecialised message. | `jinja.builtin.filter.forceescape` |
| `join_generator_identity` | A user `join` observes a different generator (reference count, code object or caller frame) from the one `indent` passes in the reference. | `jinja.builtin.filter.indent`, `jinja.builtin.filter.join` |
| `from_code_hook` | A replaced `Template.from_code` is not called: the native compiler builds the template without it, so its builtins and side effects do not appear. | `jinja.extensions.ast` |
| `import_cache_semantics` | `Environment.cache` is not called: Jinja stores compiled Python `Template` objects in it, which the native compiler does not produce. The reload rules are followed natively. | `jinja.language.import` |
| `async_iterator_code_clone` | An exact clone of the code of `AsyncLoopContext._to_iterator`, installed before the extension loads, cannot be told from the original and runs natively. | `jinja.async.callback`, `jinja.iteration.lookahead` |
| `async_iterator_reference_count` | A replaced async loop factory observes a different reference count during the call. | `jinja.async.callback`, `jinja.iteration.lookahead` |
| `block_reference_adapter` | Calling `self.<block>` with the names the compiler adds inside loops (`_loop_vars`) raises `SyntaxError` in the reference's generated Python code; the native template has no generated code. | `jinja.language.super`, `jinja.sandbox.call` |
| `escape_code_identity` | An exact clone of the code of `markupsafe.escape` is treated as the standard algorithm, not as a user callback. | `jinja.builtin.filter.forceescape` |
| `generated_code_identity` | The awaitables of a recursive loop and of `super()` do not expose the name or the code object of the reference's generated coroutine. | `jinja.async.callback` |
| `generated_module_lifetime` | A replaced `auto_aiter`, imported by Jinja's generated module, lives until that module's cycle is collected; the native render releases it at the end of the render. | `jinja.async.callback`, `jinja.iteration.lookahead` |
| `join_getter_protocol` | The attribute getter `join` passes is a native object, not a function, and the async adapter runs its Python body. | `jinja.builtin.filter.join` |
| `tojson_python_algorithm` | `tojson` runs Jinja's `do_tojson` and `htmlsafe_json_dumps`. A test requires those Python frames in the traceback, which a native port would remove. | `jinja.builtin.filter.tojson` |
| `exported_mapping_frame` | A mapping used as `Context.vars` is read by the native body, not through `get_exported`, so a user `__getitem__` sees its own caller's frame where the reference shows `get_exported`. Matching it would mean calling Jinja's `get_exported`, which the native-execution audit of this area forbids. | `jinja.language.import_context` |
| `loop_snapshot_not_live` | Two requirements contradict each other: the `repr` of an async loop must not run `AsyncLoopContext.__repr__` in Python, and the warning of its un-awaited `length` coroutine must point inside that same `__repr__`. | `jinja.callback.identity`, `jinja.iteration.lookahead` |
| `module_reference_count` | A failing import holds one reference fewer to its target during the callback. The reference keeps it alive in the frame of the Python code it generates; the native VM has no such frame, and matching the count would mean holding an artificial reference for the count alone. | `jinja.language.from_import` |

## What still runs Python

Algorithms belong in Rust and Python belongs at the boundary. These paths
still run Python code:

- `tojson` runs Jinja's Python body (an accepted debt above).
- The programmatic `Subdoc` and picture construction use python-docx and
  docxcompose objects, around a native template execution.
- Constant evaluation and syntax validation happen at compile time with the
  parser of the language the user configured; execution is native. Outside the
  closed grammar ([API.md](API.md#templates-parsed-without-jinja2s-parser)),
  Jinja's parser stays on the path.
- `save` of the exposed document model takes a python-docx snapshot before the
  native OPC writer applies the package rules.

## What is missing

### Rendering in Word and on real documents

`rendering.word_and_real_documents` is the one requirement that does not
qualify, because it names no test: its evidence is opening the output in
Microsoft Word and running the corpus over a collection of real documents.
It and the two catalog contracts that depend on it are marked
`"evidence": "manual"`: no automated run can produce that evidence, so both
gates list them as pending instead of failing, and the matrix stays short of
`fully_compatible` until it exists. The visual comparison that exists
measures fidelity under LibreOffice, not equivalence in Word.

No free tool answers the question, since the repair prompt is Word's own.
Validating against the ECMA-376 schemas would answer another one — whether the
package follows the schema — and still prove nothing about Word, while the
XML equivalence with the reference that the corpus measures already covers more
of that risk.

The path for real documents is in place; only the documents are missing.
`--real-manifest` has a differential test with a generated document
(`tests/test_cli.py`, `RealManifestTests`): each case enters as `real/<id>`, is
compared like any other, and a document the reference cannot open becomes a
`reference_error`, never a parity verdict. Copy `fixtures/real.example.json`,
point it at files in `fixtures/private/` (ignored by git) and run:

```bash
python -m paritylab.cli --real-manifest fixtures/real.json --visual required
```

### Architectural boundaries

The boundaries the crates do not draw yet, and what each one needs before it
is drawn, are in
[ARCHITECTURE.md](ARCHITECTURE.md#boundaries-still-to-establish).

### Accepted debts

Any of the [accepted debts](#accepted-debts) can be taken on if it becomes
worth its cost, which the table states; several would mean generating Python
code.

### PDF converter 0.22

The PDF adapter targets docxide-pdf 0.22 and obtains the PDF, bookmarks and
missing document fonts from one `Conversion`. Its font-registration API and
`{names, bold, italic}` JSON shape remain available. A request now has one
selected document family; glyph-rescue fallback probes are not exposed, so
on-demand loading is not guaranteed to match a fully preloaded catalog.
Library conversions no longer read `DOCXIDE_*` environment variables.

## Template schema inference

`crates/docxtpl-schema` infers the shape of the context a template reads. It
is Rust only, builds for `wasm32-unknown-unknown` and is checked by
`scripts/check_engine_boundary.sh`.

- **Tests.** `cargo test -p docxtpl-schema` pins each kind of evidence
  (attributes, loops, `{%tr %}` and `{%p %}` loops, comparisons, flags, local
  names, maps, list filters, functions, macros and their arguments, recursive
  macros, type tests, fallbacks, arithmetic and indexes) and which fields are
  verbatim. `tests/test_template_schema.py` covers the Python binding.
- **What it reads.** The same parts as `undeclared_variables`: the body,
  headers and footers. Footnotes, endnotes, comments and text boxes outside
  those parts are not read.
- **Decisions.** When the evidence disagrees, a list wins over an object,
  an object over a map, then text, number, flag; a value with no evidence but
  a reference is text. Type tests (`is string`, `is mapping`, `is number`)
  are guards, often negated, and set no type. A value only measured with
  `|length` is a list. `'Yes' in answer` records `Yes` as an expected value
  of `answer`. In the sample every text, number and flag is `null` (not filled
  in, as opposed to an empty string someone typed) and every list has one
  item, so a render with the sample takes the loop body once; the schema's
  scalar types accept null.
- **Known limits.** Values passed to filters or functions the inference does
  not know (an application's own) get no type from that use. A dynamic key
  (`data[key]`) makes a map, and a numeric one a list. Python objects with
  methods, pictures and rich text are reported as text or objects. Only the
  template is read; the real data can differ, and the result is a starting
  point for a sample, not a validation schema.

## Template and document checks

`crates/docxtpl-check` checks a rendered document's text and a template's
Jinja. It is Rust only, builds for `wasm32-unknown-unknown` and is checked by
`scripts/check_engine_boundary.sh`.

- **Tests.** `cargo test -p docxtpl-check` builds synthetic documents and
  pins each check, what it leaves alone (an ellipsis, `(a)`, list markers such
  as `a)`, two empty paragraphs, superscript runs, a plural or a numbered
  name), the paragraph index of text boxes and the bookmarks `place_markers`
  adds.
- **What it reads.** The body, headers, footers, footnotes and endnotes.
  Comments are not read. Headings are paragraphs with an outline level (direct
  or from the style) or a style named `heading 1` to `heading 9`, plus the
  style name prefixes a caller gives; numbered headings are headings, not list
  items.
- **Decisions.** A run of empty paragraphs is reported from three
  (`Options::empty_paragraphs`). Parentheses and quotation marks pair up to the
  next heading, since quotations span paragraphs. A font or size change counts
  only stretches with three letters or digits or more, and skips superscript
  and subscript. List punctuation is checked only in a list where some item at
  that level ends with `;`; an item ending with `:` before deeper items is an
  introduction. Two names are similar when they are one edit apart (two from
  twelve characters), not when they differ in digits, by a plural or gender
  ending, or in a whole short word.
- **Known limits.** The text checks report one finding per check and paragraph, at the first match.
  A heading followed only by a table or a picture counts as having content.
  `number-filter-on-text` needs the data and follows only `{% for x in path %}`
  loops. `similar-names` reads what `undeclared_variables` reads (body,
  headers, footers) and needs a template that compiles. Text the template
  writes in a different run structure than the rendered document is compared
  by excerpt, so a finding next to a value is never `in_template`.

## Template comparison

`crates/docxtpl-diff` compares two DOCX packages. It is Rust only, builds for
`wasm32-unknown-unknown` and is checked by `scripts/check_engine_boundary.sh`.

- **Tests.** `cargo test -p docxtpl-diff` builds synthetic documents and pins
  the classification of each kind of change, that Word's save noise (rsid,
  proofing marks, split runs, `_GoBack`) gives no change, that every quote is
  copied from one of the documents, and that two runs give the same JSON.
  `tests/test_document_diff.py` covers the Python binding, including a
  `comment_identity` callback that raises.
- **What it reads.** Every element lands in a field of the model, in a closed
  list of noise, or in a canonical form compared as is, so a property the
  model does not name still shows under its XML name. A part that differs and
  was not read is reported as "File part changed"; metadata parts that Word
  rewrites on every save are listed in `stats.ignored_parts` instead.
- **Tracked changes** are read as accepted; the stats say when a file holds
  them.
- **Marked DOCX** (`redline`). Body paragraphs only: changes in headers,
  footers, notes and text boxes, formatting-only changes and comment changes
  are not marked. Marks are run shading (`w:shd`) and strikethrough, not
  tracked changes. Removed paragraphs are rebuilt from the earlier version's
  text and run formatting without pictures, notes or list numbers, and a
  removed table comes back as paragraphs. The test pins the marks, that a
  picture stays in place and that the result is a package the comparison
  reads again. The PDF converter can fail on documents it cannot lay out;
  the marked DOCX does not depend on it.
- **Decisions.** The paragraph, sentence, tag and comment heuristics use fixed
  thresholds (paragraph pairing at 0.50, moved paragraphs at 0.85, moved
  sentences at 0.90 with at least 4 words and 25 characters, comments at
  0.80). Between versions with many unmatched paragraphs the expensive
  comparisons are limited to candidates that share rare words. Formatting
  axes are listed alphabetically; the first one is the change's subclass.
- **Known limits.** The heuristics can name a change in a surprising way: an
  inserted paragraph next to edited ones can turn the alignment into a moved
  paragraph or a "sentence moved" within the same paragraph. Whole-document
  layout (pagination, rendering of fields and pictures) is not compared, only
  the XML that produces it. The HTML view reproduces reading formatting, not
  pages. Labels are English only; ids, classes and axes are stable codes for
  callers that translate them. Performance has not been measured with a
  recorded workload.
