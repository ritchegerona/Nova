

"""Verification semantics for SocialEnumerator (owner decision 2026-12-05).

Unverified candidate URLs must never be reported as absent: `verified` is
None until a probe has actually run.
"""

from __future__ import annotations

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))

from nova.osint.social_enum import SocialEnumerator  # noqa: E402


def test_unverified_when_no_probe():
    """No probe => candidates only; verified is None, never False."""
    e = SocialEnumerator(platforms=["github", "facebook"])
    rows = e.enumerate("Ghost Wire")
    assert len(rows) == 2
    for r in rows:
        assert r.verified is None, "must stay unknown without a probe"
        assert r.url.startswith("https://")
        # The handle is percent-encoded, so the URL is actually valid.
        assert " " not in r.url, r.url


def test_probe_sets_verified_and_confidence():
    class Probe:
        def __call__(self, url):
            return 200 if "github" in url else 404

    e = SocialEnumerator(platforms=["github", "facebook"], probe=Probe())
    rows = {r.platform: r for r in e.enumerate("someone")}
    assert rows["github"].verified is True
    assert rows["facebook"].verified is False
    assert rows["github"].confidence > rows["facebook"].confidence


def test_unreachable_probe_stays_unknown():
    """A failed request must not be reported as 'profile absent'."""
    e = SocialEnumerator(platforms=["github"], probe=lambda url: None)
    row = e.enumerate("someone")[0]
    assert row.verified is None, "unreachable must not claim absence"


def test_private_account_flagged():
    e = SocialEnumerator(platforms=["instagram"], probe=lambda url: 403)
    row = e.enumerate("someone")[0]
    assert row.verified is True
    assert row.is_private is True
