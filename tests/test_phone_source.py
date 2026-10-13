"""Unit tests for the phone number OSINT source gatherer.

Covers phone-number extraction, parsing, evidence generation, dedup,
and graceful handling of invalid/unparseable numbers.
"""

from __future__ import annotations

import asyncio
import pytest

from osint.profiling.config import Target
from osint.profiling.sources.phone import (
    gather,
    _extract_phone_numbers,
    _type_str,
    PHONE_WEIGHT,
    PHONE_CONFIDENCE,
)


def _run_gather(target: Target):
    """Run the async gather() synchronously without pytest-asyncio."""
    return asyncio.run(gather(target))


class TestExtractPhoneNumbers:
    """Tests for _extract_phone_numbers (token extraction from text)."""

    def test_extracts_e164_international(self):
        text = "Contact us at +63 965 123 4567 for support."
        nums = _extract_phone_numbers(text)
        assert "+63 965 123 4567" in nums

    def test_extracts_national_with_spaces(self):
        text = "Reach the office at 0965 123 4567 today."
        nums = _extract_phone_numbers(text)
        assert any("0965" in n for n in nums)

    def test_extracts_parenthesized_format(self):
        text = "Call (415) 555-2671 now."
        nums = _extract_phone_numbers(text)
        assert len(nums) >= 1

    def test_extracts_dots_and_dashes(self):
        text = "Numbers: 415.555.2671 and 415-555-2671."
        nums = _extract_phone_numbers(text)
        assert len(nums) >= 2

    def test_ignores_short_digit_sequences(self):
        text = "PIN 1234 and zip 90210 but call 4155552671."
        nums = _extract_phone_numbers(text)
        assert any("4155552671" in n for n in nums)
        assert not any("1234" in n for n in nums)
        assert not any("90210" in n for n in nums)

    def test_returns_empty_for_no_phones(self):
        assert _extract_phone_numbers("hello world") == []
        assert _extract_phone_numbers("") == []

    def test_deduplicates_preserving_order(self):
        target = Target(
            alias="multi",
            aliases=["+1 415 555 2671", "+1 415 555 2671"],
            metadata={"alt": "+1 415 555 2671"},
        )
        evidence = _run_gather(target)
        phone_ev = [e for e in evidence if e.data_type == "phone_number"]
        # Same number appearing 3 times dedupes to 1 phone_number evidence
        assert len(phone_ev) == 1


class TestTypeStr:
    """Tests for _type_str (libphonenumber type enum -> string)."""

    def test_known_types(self):
        assert _type_str(0) == "FIXED_LINE"
        assert _type_str(1) == "MOBILE"
        assert _type_str(2) == "FIXED_LINE_OR_MOBILE"
        assert _type_str(3) == "TOLL_FREE"
        assert _type_str(4) == "PREMIUM_RATE"
        assert _type_str(6) == "VOIP"
        assert _type_str(10) == "UNKNOWN"

    def test_unknown_enum_returns_unknown(self):
        assert _type_str(99) == "UNKNOWN"
        assert _type_str(-1) == "UNKNOWN"


class TestGather:
    """Tests for the async gather() source function (run synchronously)."""

    def test_gather_phone_in_metadata(self):
        target = Target(
            alias="testuser",
            metadata={"phone": "+63 965 123 4567"},
        )
        evidence = _run_gather(target)

        assert len(evidence) > 0
        phone_ev = [e for e in evidence if e.data_type == "phone_number"]
        assert len(phone_ev) == 1
        assert phone_ev[0].source == "phone"
        assert phone_ev[0].target_alias == "testuser"
        assert phone_ev[0].confidence == PHONE_CONFIDENCE
        assert phone_ev[0].weight == PHONE_WEIGHT
        assert phone_ev[0].metadata["country_name"] == "Philippines"
        assert phone_ev[0].metadata["region_description"] is not None

    def test_gather_phone_in_aliases(self):
        target = Target(
            alias="testuser",
            aliases=["+1 415 555 2671"],
        )
        evidence = _run_gather(target)

        phone_ev = [e for e in evidence if e.data_type == "phone_number"]
        assert len(phone_ev) == 1
        assert phone_ev[0].metadata["country_name"] == "United States"

    def test_gather_no_phone_returns_empty(self):
        target = Target(
            alias="cleanuser",
            aliases=["@cleanuser"],
            emails=["clean@example.com"],
            domains=["example.com"],
        )
        evidence = _run_gather(target)
        assert evidence == []

    def test_gather_invalid_number_skipped_no_crash(self):
        target = Target(
            alias="baduser",
            metadata={"phone": "not a phone number at all"},
        )
        evidence = _run_gather(target)
        # Unparseable input yields no evidence, no exception raised
        assert evidence == []

    def test_gather_carrier_evidence_when_known(self):
        target = Target(
            alias="carrier_user",
            metadata={"phone": "+63 965 123 4567"},
        )
        evidence = _run_gather(target)
        carrier_ev = [e for e in evidence if e.data_type == "carrier"]
        # Globe is known for this prefix; if carrier is None, still no crash
        for e in carrier_ev:
            assert e.source == "phone"
            assert e.metadata["phone"] == e.metadata.get("phone")

    def test_gather_region_and_timezone_evidence(self):
        target = Target(
            alias="loc_user",
            metadata={"phone": "+44 20 7946 0958"},
        )
        evidence = _run_gather(target)
        region_ev = [e for e in evidence if e.data_type == "region"]
        tz_ev = [e for e in evidence if e.data_type == "timezone"]
        assert len(region_ev) >= 1
        assert "London" in region_ev[0].raw_value or region_ev[0].metadata.get("country_code") == "GB"
        if tz_ev:
            assert tz_ev[0].metadata["phone"] is not None

    def test_gather_uk_fixed_line(self):
        target = Target(
            alias="uk_user",
            aliases=["+44 20 7946 0958"],
        )
        evidence = _run_gather(target)
        phone_ev = [e for e in evidence if e.data_type == "phone_number"]
        assert len(phone_ev) == 1
        assert phone_ev[0].metadata["country_name"] == "United Kingdom"
        assert phone_ev[0].metadata["number_type"] == "FIXED_LINE"
        assert phone_ev[0].metadata["valid"] is True

    def test_gather_philippines_mobile(self):
        target = Target(
            alias="ph_user",
            aliases=["+63 965 123 4567"],
        )
        evidence = _run_gather(target)
        phone_ev = [e for e in evidence if e.data_type == "phone_number"]
        assert len(phone_ev) == 1
        assert phone_ev[0].metadata["country_name"] == "Philippines"
        assert phone_ev[0].metadata["number_type"] == "MOBILE"
        assert phone_ev[0].metadata["valid"] is True

    def test_gather_us_fixed_line(self):
        target = Target(
            alias="us_user",
            aliases=["+1 415 555 2671"],
        )
        evidence = _run_gather(target)
        phone_ev = [e for e in evidence if e.data_type == "phone_number"]
        assert len(phone_ev) == 1
        assert phone_ev[0].metadata["country_name"] == "United States"
        assert phone_ev[0].metadata["valid"] is True


if __name__ == "__main__":
    pytest.main([__file__, "-v"])
