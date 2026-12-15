"""Infer the shape of the data a DOCX template reads.

``infer_schema`` walks the template's Jinja (body, headers and footers) and
returns a :class:`TemplateSchema`: a JSON Schema of the context, a sample
context with every value left unfilled (``None``), a flat list of fields and the names
the template calls as functions. Attributes make objects, loops make lists,
comparisons with strings give text with its expected values, arithmetic and
numeric comparisons give numbers, and a value only tested in a condition is a
flag. It is an inference from the template alone; the real data may differ.
"""
from __future__ import annotations

import json
import os
from dataclasses import dataclass
from typing import Any, BinaryIO, Literal

Source = str | bytes | bytearray | memoryview | os.PathLike[str] | BinaryIO
Kind = Literal["text", "number", "boolean", "object", "list", "map"]

__all__ = ["Field", "TemplateSchema", "infer_schema"]


@dataclass(frozen=True)
class Field:
    """One field, with its path written ``a.b``, ``a[]`` (list items) or ``a{}`` (map values)."""

    path: str
    kind: Kind
    options: tuple[str, ...]
    printed: bool
    condition: bool
    optional: bool
    verbatim: bool


@dataclass(frozen=True)
class TemplateSchema:
    """What a template reads: a JSON Schema, a sample context, fields and functions."""

    schema: dict[str, Any]
    sample: dict[str, Any]
    fields: tuple[Field, ...]
    functions: tuple[str, ...]

    def field(self, path: str) -> Field | None:
        """The field at ``path``, if the template reads one."""
        return next((field for field in self.fields if field.path == path), None)


def _read(source: Source) -> bytes:
    if isinstance(source, (bytes, bytearray, memoryview)):
        return bytes(source)
    if isinstance(source, (str, os.PathLike)):
        with open(os.fspath(source), "rb") as handle:
            return handle.read()
    data = source.read()
    if not isinstance(data, bytes):
        raise TypeError("a file-like source must be opened in binary mode")
    return data


def infer_schema(template: Source) -> TemplateSchema:
    """Infer the data a DOCX template (path, bytes or binary file) reads.

    Raises ``ValueError`` when the template's Jinja does not parse.
    """
    from . import _extension

    data: dict[str, Any] = json.loads(_extension().infer_template_schema(_read(template)))
    fields = tuple(
        Field(path=f["path"], kind=f["kind"], options=tuple(f["options"]), printed=f["printed"],
              condition=f["condition"], optional=f["optional"], verbatim=f["verbatim"])
        for f in data["fields"]
    )
    return TemplateSchema(schema=data["schema"], sample=data["sample"], fields=fields, functions=tuple(data["functions"]))
