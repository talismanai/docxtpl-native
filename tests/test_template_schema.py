"""docxtpl_native.schema: inferring the data a template reads, from Python."""
from __future__ import annotations

import io
import tempfile
import unittest
import zipfile
from pathlib import Path

from docxtpl_native.schema import TemplateSchema, infer_schema

NS = 'xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"'


def docx(*texts: str) -> bytes:
    body = "".join(f'<w:p><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>' for text in texts)
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("[Content_Types].xml", '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>')
        archive.writestr("_rels/.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        archive.writestr("word/document.xml", f'<w:document {NS}><w:body>{body}<w:sectPr/></w:body></w:document>')
    return buffer.getvalue()


TEMPLATE = docx(
    "Dear {{ client.name }},",
    "{% for item in order.items %}{{ item.label }}: {{ item.price|round(2) }}{% endfor %}",
    "{% if kind == 'company' %}Company{% endif %}{% if signed %}Signed{% endif %} {{ format_date(today) }}",
)


class InferSchemaTest(unittest.TestCase):
    def test_objects_lists_numbers_flags_and_suggestions(self) -> None:
        result = infer_schema(TEMPLATE)
        self.assertIsInstance(result, TemplateSchema)
        self.assertEqual(result.sample, {
            "client": {"name": None}, "order": {"items": [{"label": None, "price": None}]}, "kind": None, "signed": None, "today": None,
        })
        self.assertEqual(result.schema["properties"]["kind"], {"type": ["string", "null"], "examples": ["company"]})
        self.assertEqual(result.functions, ("format_date",))
        price = result.field("order.items[].price")
        assert price is not None
        self.assertEqual(price.kind, "number")
        name = result.field("client.name")
        assert name is not None
        self.assertTrue(name.printed and name.verbatim and not name.condition)

    def test_reads_paths_and_binary_files(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "template.docx"
            path.write_bytes(TEMPLATE)
            self.assertEqual(infer_schema(path).sample, infer_schema(TEMPLATE).sample)
            with path.open("rb") as handle:
                self.assertEqual(infer_schema(handle).sample, infer_schema(TEMPLATE).sample)

    def test_a_template_that_does_not_parse_raises_value_error(self) -> None:
        with self.assertRaises(ValueError):
            infer_schema(docx("{% if x %}never closed"))


if __name__ == "__main__":
    unittest.main()
