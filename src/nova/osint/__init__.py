"""NOVA OSINT package — authorized security research tooling.

Modules:
    identity_mapper   - Alias-to-real-name correlation engine
    social_enum       - Cross-platform username enumeration
    email_harvest     - Public email harvesting utilities
    metadata_extractor - EXIF/document metadata extraction
    correlator        - Cross-source identity correlation & scoring
    report_generator  - Evidence-chain report generation

Authorized use only: targets must be owned by the user or covered by
explicit written permission. Never store credentials, keys, or live
target data in this package.
"""

from __future__ import annotations

from .agent_integration import (
    auto_run,
    is_osint_task,
    run_osint_pipeline,
    scan_for_osint,
)
from .correlator import Correlator, IdentityProfile
from .email_harvest import EmailHarvester, EmailRecord
from .identity_mapper import (
    EvidenceRecord,
    IdentityCandidate,
    IdentityMapper,
)
from .metadata_extractor import MetadataExtractor, MetadataResult
from .osint_orchestrator import run_osint_orchestrator
from .osint_trigger import OsintTrigger, OsintTriggerResult
from .report_generator import ReportGenerator
from .social_enum import PLATFORM_URL_TEMPLATES, SocialEnumerator, SocialProfile

__all__ = [
    "PLATFORM_URL_TEMPLATES",
    "Correlator",
    "EmailHarvester",
    "EmailRecord",
    "EvidenceRecord",
    "IdentityCandidate",
    "IdentityMapper",
    "IdentityProfile",
    "MetadataExtractor",
    "MetadataResult",
    "OsintTrigger",
    "OsintTriggerResult",
    "ReportGenerator",
    "SocialEnumerator",
    "SocialProfile",
    "auto_run",
    "is_osint_task",
    "run_osint_orchestrator",
    "run_osint_pipeline",
    "scan_for_osint",
]