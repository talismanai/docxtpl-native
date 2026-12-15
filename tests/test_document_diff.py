"""docxtpl_native.diff: comparing two versions of a template from Python."""
from __future__ import annotations

import io
import tempfile
import unittest
import zipfile
from pathlib import Path

from docxtpl_native.diff import Comparison, compare_documents

NS = ('xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" '
      'xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml"')


def paragraph(para_id: str, text: str) -> str:
    return f'<w:p w14:paraId="{para_id}"><w:r><w:t xml:space="preserve">{text}</w:t></w:r></w:p>'


def docx(body: str, comments: str | None = None) -> bytes:
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", zipfile.ZIP_DEFLATED) as archive:
        archive.writestr("[Content_Types].xml", '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="xml" ContentType="application/xml"/><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/></Types>')
        archive.writestr("_rels/.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>')
        archive.writestr("word/document.xml", f'<w:document {NS}><w:body>{body}<w:sectPr/></w:body></w:document>')
        if comments is not None:
            archive.writestr("word/_rels/document.xml.rels", '<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/></Relationships>')
            archive.writestr("word/comments.xml", f'<w:comments {NS}>{comments}</w:comments>')
    return buffer.getvalue()


BEFORE = docx(paragraph("00000001", "Payment is due in 30 days.")
              + paragraph("00000002", "{% if signed %}Signed{% endif %} by {{ client }}."))
AFTER = docx(paragraph("00000001", "Payment is due in 90 days.")
             + paragraph("00000002", "{% if signed and dated %}Signed{% endif %} by {{ client }}."))


def commented(text: str) -> bytes:
    body = ('<w:p w14:paraId="00000003"><w:commentRangeStart w:id="1"/><w:r><w:t>anchored</w:t></w:r>'
            '<w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r></w:p>')
    return docx(body, f'<w:comment w:id="1" w:author="Ana"><w:p><w:r><w:t>{text}</w:t></w:r></w:p></w:comment>')


class DocumentDiffTests(unittest.TestCase):
    def test_changes_are_classified_with_stable_ids(self) -> None:
        result = compare_documents(BEFORE, AFTER, names=("v1.docx", "v2.docx"))
        self.assertIsInstance(result, Comparison)
        rows = [(c["id"], c["class"], c["subclass"], c["severity"], c["action"]) for c in result.changes]
        self.assertEqual(rows, [
            ("p:00000001:word", "text", "word", "substantive", "mod"),
            ("p:00000002:condition", "logic", "condition", "substantive", "mod"),
        ])
        self.assertEqual(result.change("p:00000001:word")["detail"], "Payment is due in [-30-] [+90+] days.")
        self.assertEqual(result.inventory["variables"]["added"], ["dated"])
        self.assertEqual(result.counts["total"], 2)
        self.assertEqual(repr(result), "<Comparison v1.docx → v2.docx: 2 changes>")

    def test_paths_files_and_views(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            a, b = Path(directory, "a.docx"), Path(directory, "b.docx")
            a.write_bytes(BEFORE)
            b.write_bytes(AFTER)
            from_paths = compare_documents(a, str(b))
            with a.open("rb") as fa, b.open("rb") as fb:
                from_files = compare_documents(fa, fb)
        self.assertEqual(from_paths.stats["name_before"], "a.docx")
        self.assertEqual(from_paths.to_dict(), from_files.to_dict())
        self.assertIn("p:00000001:word", from_paths.text())
        self.assertIn("<ins>", from_paths.html())
        self.assertIn('class="scell scell-a"', from_paths.html("side"))
        self.assertTrue(from_paths.page().startswith("<!doctype html>"))
        with zipfile.ZipFile(io.BytesIO(from_paths.redline())) as marked:
            xml = marked.read("word/document.xml").decode()
        self.assertIn('w:fill="FED7D7"', xml)
        self.assertIn(">30<", xml.replace('xml:space="preserve"', ""))
        with self.assertRaises(ValueError):
            from_paths.html("diagonal")  # type: ignore[arg-type]

    def test_comment_identity_callback(self) -> None:
        a, b = commented("{{due:When?}}"), commented("{{due:Which date exactly should be printed here}}")
        plain = compare_documents(a, b)
        self.assertEqual([c["action"] for c in plain.changes], ["del", "add"])
        tagged = compare_documents(a, b, comment_identity=lambda text: text.strip("{}").split(":")[0] or None)
        self.assertEqual([(c["class"], c["subclass"], c["action"]) for c in tagged.changes], [("comment", "text", "mod")])
        self.assertEqual(tagged.comment_tree()[0]["identity"], "due")

        def broken(text: str) -> str | None:
            raise RuntimeError("identity failed")

        with self.assertRaisesRegex(RuntimeError, "identity failed"):
            compare_documents(a, b, comment_identity=broken)

    def test_invalid_input_raises(self) -> None:
        with self.assertRaisesRegex(ValueError, "not a DOCX package"):
            compare_documents(b"not a zip", AFTER)


if __name__ == "__main__":
    unittest.main()
