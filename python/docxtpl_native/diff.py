"""Compare two versions of a DOCX template.

``compare_documents`` returns a :class:`Comparison`: every change has a
stable ``id`` (from Word's paragraph and comment identities), a ``class``
(``text``, ``logic``, ``format``, ``structure``, ``comment``, ``property``), a
``subclass`` (the exact axis), a ``severity`` (``substantive``, ``cosmetic``,
``metadata``) and an ``action`` (``add``, ``del``, ``mod``, ``move``). The
comparison itself runs in the native engine.
"""
from __future__ import annotations

import json
import os
from collections.abc import Callable, Sequence
from typing import Any, BinaryIO, Literal

Source = str | bytes | bytearray | memoryview | os.PathLike[str] | BinaryIO
View = Literal["unified", "side"]

__all__ = ["Comparison", "compare_documents"]


def _read(source: Source) -> tuple[bytes, str | None]:
    if isinstance(source, (bytes, bytearray, memoryview)):
        return bytes(source), None
    if isinstance(source, (str, os.PathLike)):
        path = os.fspath(source)
        with open(path, "rb") as handle:
            return handle.read(), os.path.basename(path)
    data = source.read()
    if not isinstance(data, bytes):
        raise TypeError("a file-like source must be opened in binary mode")
    name = getattr(source, "name", None)
    return data, os.path.basename(name) if isinstance(name, str) else None


class Comparison:
    """The result of comparing two DOCX packages."""

    def __init__(self, native: Any) -> None:
        self._native = native
        self._data: dict[str, Any] = json.loads(native.json())

    @property
    def changes(self) -> list[dict[str, Any]]:
        """The changes, in document order."""
        return self._data["changes"]

    @property
    def counts(self) -> dict[str, Any]:
        return self._data["counts"]

    @property
    def stats(self) -> dict[str, Any]:
        return self._data["stats"]

    @property
    def inventory(self) -> dict[str, Any]:
        """Jinja variables added and removed, and tag integrity problems."""
        return self._data["inventory"]

    def change(self, change_id: str) -> dict[str, Any] | None:
        return next((c for c in self.changes if c["id"] == change_id), None)

    def to_dict(self) -> dict[str, Any]:
        return json.loads(json.dumps(self._data))

    def text(self) -> str:
        """The comparison as compact text: an overview, then one or two lines per change."""
        return self._native.text()

    def html(self, view: View = "unified") -> str:
        """The document view as an HTML fragment, to place inside an element
        with the ``docx-diff`` class next to the styles of :meth:`page`."""
        return self._native.html(view)[0]

    def comment_tree(self, view: View = "unified") -> list[dict[str, Any]]:
        return json.loads(self._native.html(view)[1])

    def page(self, view: View = "unified") -> str:
        """The comparison as a self-contained HTML page."""
        return self._native.page(view)

    def redline(self) -> bytes:
        """The later version as a DOCX with the changes marked in place: text
        that entered on green, text that left in red struck through, moved
        text in amber. Headers, footers, notes, text boxes and formatting-only
        changes are not marked."""
        return self._native.redline()

    def media(self, side: Literal["a", "b"], part: str) -> tuple[str, bytes] | None:
        """A picture's media type and bytes, by side and package part."""
        return self._native.media(side, part)

    def __len__(self) -> int:
        return len(self.changes)

    def __repr__(self) -> str:
        return f"<Comparison {self.stats['name_before']} → {self.stats['name_after']}: {len(self)} changes>"


def compare_documents(
    before: Source,
    after: Source,
    *,
    names: tuple[str, str] | None = None,
    sentence_abbreviations: Sequence[str] | None = None,
    heading_style_prefixes: Sequence[str] = ("heading",),
    ignored_properties: Sequence[str] = (),
    comment_identity: Callable[[str], str | None] | None = None,
) -> Comparison:
    """Compare two DOCX packages (paths, bytes or binary files).

    ``sentence_abbreviations`` lists abbreviations whose period does not end a
    sentence (``"Art."``); ``None`` uses an English default. Paragraph styles
    whose name starts with one of ``heading_style_prefixes`` are headings.
    ``ignored_properties`` names custom document properties left out of the
    comparison. ``comment_identity`` receives a comment's text and may return
    an identity: comments with the same identity are the same comment even
    when the rest of their text changed. An exception it raises propagates.
    """
    from . import _extension

    data_a, name_a = _read(before)
    data_b, name_b = _read(after)
    if names is None:
        names = (name_a or "before.docx", name_b or "after.docx")
    native = _extension().compare_documents(
        data_a, data_b, (str(names[0]), str(names[1])),
        None if sentence_abbreviations is None else [str(a) for a in sentence_abbreviations],
        [str(p) for p in heading_style_prefixes], [str(p) for p in ignored_properties],
        comment_identity,
    )
    return Comparison(native)
