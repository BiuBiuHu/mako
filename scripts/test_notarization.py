"""Offline receipt validation. This test never submits to Apple."""
import unittest
from notarize_macos import verify_receipt


class ReceiptTest(unittest.TestCase):
    def test_receipt(self):
        result = dict(status="Accepted", id="job")
        log = dict(status="Accepted", jobId="job", sha256="zip", ticketContents=[dict(cdhash="code")])
        verify_receipt(result, log, "zip", "code")
        for change in [dict(status="Invalid"), dict(jobId="other"), dict(sha256="wrong"),
                       dict(ticketContents=[dict(cdhash="other")]), dict(ticketContents=[])]:
            with self.subTest(change=change), self.assertRaises(ValueError):
                verify_receipt(result, dict(log, **change), "zip", "code")
        with self.assertRaises(ValueError):
            verify_receipt(dict(result, status="In Progress"), log, "zip", "code")


if __name__ == "__main__":
    unittest.main()
