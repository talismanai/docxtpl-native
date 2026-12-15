# Changelog

Notable changes per release. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Versions follow
[Semantic Versioning](https://semver.org/); before 1.0, a minor version may
break the API or change rendered output.

The section of a version becomes the opening of its GitHub release notes, so
write it for someone deciding whether to upgrade.

## [Unreleased]

## [0.6.0] - 2026-12-15

Tools for the people who write templates: infer the data a template reads,
compare two versions of a template, and check a template and the documents it
renders. Jinja errors say what to fix, no-break spaces typed inside tags work,
and converting a document whose comments hold accented words no longer panics.
Templates that rendered before render the same documents.

### Added

- `docxtpl-diff`: compares two versions of a DOCX template and returns a
  changeset with stable ids, classes, axes and severities, the Jinja
  inventory of both versions, an HTML view, a compact text form and a marked
  DOCX of the later version. In Rust
  as `docxtpl::diff` (feature `diff`, included in `browser`), in Python as
  `docxtpl_native.diff.compare_documents`.
- `docxtpl-schema`: infers the shape of the data a template reads (objects,
  lists, maps, text with its expected values, numbers and flags) as a JSON
  Schema, a sample context and a list of fields. In Rust as
  `docxtpl::schema` (feature `schema`), in Python as
  `docxtpl_native.schema.infer_schema`.
- `TplCore::analysis_source` returns the Jinja source `undeclared_variables`
  analyzes.
- `docxtpl-check`: checks the text of a rendered document (leftover Jinja,
  spacing, punctuation, empty paragraphs, empty headings, colons with nothing
  after them, unpaired parentheses and quotation marks, font changes, list
  punctuation), says which findings the template's own text already has, and
  checks a template's Jinja without rendering it (element tags that drop
  content, `-%}` that deletes text or joins a formatted paragraph, Jinja in
  text boxes, headers and notes, similar names, `|int`/`|float` on locale
  numbers given the data). Findings carry their part and paragraph, and
  `place_markers` bookmarks them for a PDF converter. In Rust as
  `docxtpl::check` (feature `check`).

### Changed

- Jinja syntax errors name the block left open and the tag that closes it, the
  open block a stray `endif`/`endfor`/`else`/`elif` belongs to, and the
  closest statement to a misspelled one; `{% else if %}` asks for `elif`, `=`
  in a condition for `==`; a missing expression, an unclosed comment and an
  unclosed raw block say so. Runtime errors suggest the closest filter or test
  name and name the attribute read from an undefined value, the value that
  cannot hold an `in` check, the filter called with a wrong argument count and
  the macro called with too many arguments. Error kinds are unchanged.

### Fixed

- PDF conversion of a document with comments no longer panics when a comment
  holds a word wider than its balloon with a multi-byte character such as
  `É`: the converter moves to docxide-pdf `v0.23.0-talisman.2`, which wraps
  the balloon between whole characters.
- Unicode spaces inside a tag, such as the no-break space word processors
  type (U+00A0 between `{%` and `if`), separate tokens as in Jinja instead of failing
  with "unexpected character". Template text and string literals keep them.

## [0.5.0] - 2026-12-09

### Changed

- Update the PDF converter to docxide-pdf `v0.23.0-talisman.1`, upstream
  0.23.0 with the same fork options as `v0.22.0-talisman.6` (range links,
  picture resolution, draft pictures, picture cache, part cache). PDFs change
  where upstream's rendering changed: tables split across pages (repeated
  header rows, outer borders at the break, double and thick-thin borders),
  DrawingML colours and gradients, glow, soft-edge and reflection effects,
  highlights, standard ligatures, short-form fields and simple PAGE and
  NUMPAGES fields. JPEG pictures are re-encoded on up to four threads where
  threads are available. `PdfOptions` is unchanged.

## [0.4.0] - 2026-11-29

A host that renders, links and converts the same template again and again
(an interactive preview) can keep the document in memory between those steps
and save it once. Saving copies untouched entries as they are instead of
compressing them again. Rendered documents have the same entries, in the same
order, with the same contents; only the ZIP container bytes differ.

### Added

- `docxtplrs::package::Package`: `try_get` (a member's bytes, or the error
  its check found), `verify` (check every member now), `names`, `remove`, and
  `to_bytes_with(Rewritten::Store)`, which writes replaced and added members
  uncompressed, for a document the same process reads back right away.
- `docxtpl-wasm`: `document::render_document_package` renders a `Package` and
  returns the rendered `Package`, with no ZIP written or read in between.
  `render_document` is now that function plus `Package::from_bytes` and
  `to_bytes`. In the engine fork, `TplCore::from_package` and
  `TplCore::save_package` do the same for a core.
- `docxtpl-markers`: `anchor_inline_markers_in`,
  `anchor_inline_markers_or_strip_in`, `place_relative_markers_in` and
  `strip_markers_in` change a `Package` in place and report what they did.
  The byte functions are unchanged.
- `docxtpl-pycompat`: `Dom::iter_descendants` and `Dom::iter_all_elements`,
  lazy versions of `descendants` and `all_elements` for a search that stops
  at its first match.
- `docxtpl-pdf`: `PdfOptions::part_cache`. The converter keeps the parts
  earlier conversions in the process read (decoded embedded fonts, pictures)
  and the font subsets they wrote. It is off by default, and the PDF is the
  same with it on or off.
- WebAssembly ABI: `docxtpl_output_clear` releases the output once the host
  has copied it, and `abi::envelope_owned` frames a body without copying it
  into a second buffer. `@docxtpl/wasm` calls `docxtpl_output_clear` after
  reading each result, when the module exports it.

### Changed

- `Package::from_bytes` keeps one copy of the archive (as `from_bytes_arc`
  does with the shared bytes), and every deflated or stored member keeps its
  compressed bytes until it is read. Saving raw-copies every member that was
  never replaced, read or not, with its original compressed bytes and CRC-32.
  Before, every saved member was compressed again at level 6. A render of a
  12 MB template with 11 MB of embedded fonts saved its archive several times
  per render, each time compressing again what the template already held.
- A member is checked against its CRC-32 and size when it is first read, not
  when the package is opened. Opening fails only on a damaged central
  directory. A damaged member reads as empty through `get`, fails through
  `try_get`, and makes the next save fail. A member that is never read is
  copied unchecked, and the reader of the output detects the damage. The
  byte entry points that render a document (`render` and `docxtpl_render`,
  `render_document`, `render_subdocument`), the host core and the Python
  binding still check every member when they open a document, so they fail
  where they did before; only the in-memory API defers the checks.
- WebAssembly ABI: every export releases the previous output when it starts,
  instead of holding it until it returns. An input that points into the
  previous output keeps it until the call returns, so a host can still pass a
  result straight back.
- Faster rendering, with the same output. A parsed XML tree no longer copies
  every namespace declaration in scope into each element. `patch_xml` runs its
  vMerge/hMerge passes only on parts that contain a `{% vm %}` or `{% hm %}`
  tag. `~` sizes its result before writing it. Top-level context names are
  found through an index instead of a scan.
- Update the PDF converter to docxide-pdf `v0.22.0-talisman.6`, which adds
  the part cache. `docxtpl-pdf` 0.4.0 requires that release
  (`PdfOptions::part_cache` forwards to it) and does not build against
  `v0.22.0-talisman.5`. Embedded fonts whose font key is a real GUID are now
  de-obfuscated with that key, as ECMA-376 specifies, and a font that cannot
  be subset is no longer embedded whole under subset glyph ids. PDFs of
  documents that embed obfuscated fonts change: their text now reads
  correctly. Other PDFs do not change.

## [0.3.5] - 2026-11-28

### Fixed

- `docxtpl-wasm`: rich text in a prepared context (`Ctx::Rich`) reaches the
  template as a `RichText` object, as docxtpl's does, instead of a markup
  string. `is string` is now false, `xml` holds the run XML, an empty one is
  true, and `|e` keeps it markup. Templates that read a value's text through
  `value.xml` when it is not a string now take that branch and compare equal
  where they did not. Without autoescape, printing it, `{{r }}`, `~`,
  `|string`, `|safe` and the string filters give the same output as before;
  with autoescape, `~`, `|string` and the string filters now give plain text,
  escaped on output, as Jinja2 does.
- `docxtpl-wasm`: with autoescape, `join` returns markup when the separator or
  an item is markup, escaping the other pieces, as Jinja2 does. It used to
  return a plain string, escaped again on output.
- `docxtpl-wasm`: the `strip`, `lstrip` and `rstrip` string methods take
  Python's `chars` argument (`'a, '.rstrip(' ,')` is `'a'`) and, without it,
  also strip U+001C to U+001F as `str.isspace` does. The argument used to be
  ignored and only whitespace was stripped.

## [0.3.4] - 2026-11-28

### Added

- `docxtpl-pdf`: `PdfOptions::picture_resolution`, `draft_pictures` and
  `picture_cache`, for a PDF shown where it is made (a live preview that
  converts again after every edit): resample pictures to a lower resolution,
  resample them cheaply and write them as JPEG, and reuse the pictures earlier
  conversions in the process encoded with the same settings (up to 64 MiB).
  Off by default: without them the output does not change.

### Changed

- Update the PDF converter to docxide-pdf `v0.22.0-talisman.5`, on upstream
  `fe2cd29fb`. `Compression::Fast` now also changes pictures: JPEGs that need
  no change are embedded as stored, other pictures are written as Flate
  without a JPEG trial, and only pictures above 384 ppi are resampled, with
  the thumbnail filter. That is faster and can be several times larger with
  screenshots; `draft_pictures` keeps them small. The default compression
  writes the same PDF as before.

### Fixed

- `docxtpl-wasm`: the `string` filter turns a picture into its run XML, as
  `str(InlineImage)` does under docxtpl. It returned the picture's internal
  placeholder, so a template that tests or edits a picture's markup
  (`'pic:pic' in picture|string`, `picture|string|replace(...)`) dropped the
  picture or left it unchanged in `render_document`, while docxtpl kept or
  changed it.

## [0.3.3] - 2026-11-27

### Fixed

- Update the PDF converter to docxide-pdf `v0.22.0-talisman.4`: a floating
  picture now keeps its own range-link rectangle. In 0.3.2, contrary to its
  notes, a floating picture laid out between a range's first and last lines
  was merged into the middle rectangle, which could then cover content
  outside the range.

## [0.3.2] - 2026-11-27

### Changed

- Update the PDF converter to docxide-pdf `v0.22.0-talisman.3`: range links
  now cover floating pictures anchored in a range (body, table cells, VML) and
  a picture alone in a text box, each floating picture with its own rectangle.

## [0.3.1] - 2026-11-25

### Changed

- Update the PDF converter to docxide-pdf `v0.22.0-talisman.2`.
- Copy only the requested XML subtree when duplicating a DOM node, reducing
  allocation work for templates with repeated formatting copies.
- Stop searching descendants as soon as a matching element is found.

## [0.3.0] - 2026-11-23

### Changed

- **PDF converter** (`docxtpl-pdf`): docxide-pdf `v0.22.0-talisman.1`, based
  on upstream 0.22 with the fork's compression, layout optimizations and
  bookmark range links. The adapter uses `convert()` and its returned PDF,
  bookmarks and missing fonts. Font registration remains thread-local.
- **Font requests** keep the `{names, bold, italic}` JSON shape, but `names`
  now contains one selected document family. The converter no longer exposes
  its fallback probes for glyph rescue; on-demand loading does not guarantee
  the result of preloading a complete fallback catalog. A failed conversion
  clears pending requests. Library conversions no longer read `DOCXIDE_*`.

## [0.2.2] - 2026-11-19

### Added

- **Range links** (`docxtpl-pdf`): `PdfOptions::range_links` takes
  `RangeLink`s (start and end bookmark names, a URI and an optional heading
  URI) and the converter writes invisible link annotations over the text and
  inline pictures laid out between the two bookmarks — whether they sit
  between paragraphs or between the runs of a line — with at most three
  rectangles per range and page (first line, the lines between, last line),
  plus a link over the range's leading bold lines when a heading URI is given.
  A caller that links a place in the PDF back to its template no longer has
  to find the text in the PDF itself. Without range links the PDF is
  unchanged.
- **Relative markers as bookmarks** (`docxtpl-markers`):
  `place_relative_markers` inserts a marker the render lost as a point
  bookmark of its own, a number of characters before the marker it counts back
  from (splitting the run there), for a converter that places bookmarks inside
  a line itself, where moving markers to paragraph anchors is not needed.

## [0.2.1] - 2026-11-19

### Security

- **quick-xml 0.42**, for RUSTSEC-2026-0194 (quadratic duplicate-attribute
  check) and RUSTSEC-2026-0195 (unbounded namespace declarations). Text and
  attribute values with entity and character references parse as before.
  Namespace-aware XML readers now reject more
  than 128 simultaneous namespace bindings, including inherited declarations;
  this security limit is retained rather than disabled.

## [0.2.0] - 2026-11-19

### Added

- **PDF options** (`docxtpl-pdf`): `docx_to_pdf_with` and
  `docx_to_pdf_marked_with` take `PdfOptions`. `compression(Compression::Fast)`
  writes the same PDF several times faster as a larger file, for a PDF shown
  where it is made, such as a live preview converted again on every edit.

### Changed

- **PDF converter** (`docxtpl-pdf`): docxide-pdf `v0.21.4-talisman.2`, which
  lays out and draws text about twice as fast with byte-identical output, and
  adds the compression option above.

## [0.1.0] - 2026-11-19

The first release. Experimental: read [Status and limits](README.md#status-and-limits)
before depending on it.

### Added

- **Rust engine** (`docxtpl-wasm`): renders docxtpl templates without Python,
  as a library and as a WebAssembly module with no imports. Contexts carry
  pictures, rich text and subdocuments; an embedder adds filters, globals and
  its own exports (`export_bytes!`, `abi::envelope`).
- **Jinja2 builtins with Python semantics**: filters, tests, globals,
  `str`/`list`/`dict` methods, `%` and `str.format`.
- **Python behaviours without Python** (`docxtpl-pycompat`): lxml tree
  semantics, python-docx relationships, pictures as Pillow reads and rotates
  them (PNG, JPEG, GIF, BMP, WebP, TIFF), `str`, `repr` and `str.isspace`, and
  `re` replacement templates.
- **Markers** (`docxtpl-markers`): bookmarks inside a line moved to anchors at
  the start of their paragraph, with the offset that finds the spot again, so
  a document that links back to its template is laid out like one that does
  not.
- **PDF** (`docxtpl-pdf`): DOCX to PDF with a Word-compatible layout for a host
  with no file system, with fonts registered in memory and fetched on demand,
  and the page positions of the document's bookmarks.
- **One dependency** (`docxtpl`): the engine and its layers behind one crate
  and one revision, a feature per layer, with the MiniJinja that template
  values belong to.
- **Host core** (`docxtpl-core`): the package writer of python-docx 1.2.0 and
  the libxml2 policies shared by language bindings.
- **Python binding** (`docxtpl_native`): the `DocxTemplate` API of docxtpl
  0.20.2 with the package's own classes, so docxtpl is not a dependency.
  Native access to the document's package (`open_package`,
  `commit_package`), custom Jinja2 delimiters, a native parser for a closed
  template grammar, a package written in Rust on save, and
  `python -m docxtpl_native`. Subdocuments need the `subdoc` extra. An
  unsupported feature raises `UnsupportedFeature`; nothing falls back to
  docxtpl.
- **Host side of the ABI** (`js/`, `@docxtpl/wasm`): load a module, call its
  exports, read envelopes and answer its font lookups, with no dependencies.
- **Differential laboratory** (`paritylab`): compares documents and
  render-time behaviour with the pinned Python reference.
- **Audited forks** of docxtplrs, MiniJinja and zlib-rs, with provenance
  manifests that `scripts/check_vendor.py` verifies.

### Known limits

- Three deliberate differences from docxtpl's output, and differences that
  only code inspecting CPython or Jinja2's generated Python can observe; both
  are listed with their reasons in [docs/STATUS.md](docs/STATUS.md).
- Some paths still run Python code ([docs/STATUS.md](docs/STATUS.md#what-still-runs-python)).
- `tuple + tuple` gives a list, `{% break %}` works without the `loopcontrols`
  extension, and error messages differ from Jinja2.
- Not validated in Microsoft Word or on documents outside the generated
  corpus.
- `docxtpl-pdf` needs Rust 1.96 (the rest of the engine needs 1.93), and a
  WebAssembly module that links it imports four wasm-bindgen placeholders the
  host has to supply.
