"""Social media username enumeration for authorized OSINT research.

Attempts to discover public profiles across common platforms using
headless browser checks and search-engine snippets. Does not scrape
private content or authenticate to any service.
"""

from __future__ import annotations

import re
from dataclasses import dataclass, field
from typing import Callable, Optional
from urllib.parse import quote


@dataclass
class SocialProfile:
    platform: str
    username: str
    url: str
    display_name: Optional[str] = None
    bio: Optional[str] = None
    follower_count: Optional[int] = None
    is_private: Optional[bool] = None
    last_post_date: Optional[str] = None
    confidence: float = 0.5
    # Whether the URL was actually probed. None means unverified (the default,
    # offline path); True/False are only set once a probe has run. Consumers
    # must treat None as "unknown", never as "does not exist".
    verified: Optional[bool] = None

    def to_dict(self) -> dict:
        return {
            "platform": self.platform,
            "username": self.username,
            "url": self.url,
            "display_name": self.display_name,
            "bio": self.bio,
            "follower_count": self.follower_count,
            "is_private": self.is_private,
            "last_post_date": self.last_post_date,
            "confidence": self.confidence,
            "verified": self.verified,
        }


PLATFORM_URL_TEMPLATES = {
    "facebook": "https://www.facebook.com/{username}",
    "instagram": "https://www.instagram.com/{username}",
    "twitter": "https://x.com/{username}",
    "tiktok": "https://www.tiktok.com/@{username}",
    "linkedin": "https://www.linkedin.com/in/{username}",
    "github": "https://github.com/{username}",
    "tryhackme": "https://tryhackme.com/p/{username}",
    "telegram": "https://t.me/{username}",
}


class SocialEnumerator:
    """Enumerate social profiles for a given username across platforms.

    ``probe`` is an injectable `(url) -> int|None` callable returning the HTTP
    status a request to that URL produced, or None when the request could not
    be made. It defaults to `None`, which means *no* probing happens: the
    enumerator returns candidate URLs with `verified=None`, which consumers
    must read as "unknown", not "absent". Pass a real probe (or the
    `web_fetch`-backed one) to get `verified=True/False`.
    """

    def __init__(
        self,
        platforms: Optional[list[str]] = None,
        probe: Optional[Callable[[str], Optional[int]]] = None,
        timeout: float = 10.0,
    ):
        self.platforms = platforms or list(PLATFORM_URL_TEMPLATES.keys())
        self.probe = probe
        self.timeout = timeout

    def enumerate(self, username: str) -> list[SocialProfile]:
        results: list[SocialProfile] = []
        for platform in self.platforms:
            template = PLATFORM_URL_TEMPLATES.get(platform)
            if not template:
                continue
            # Percent-encode the handle so spaces/unicode produce a valid URL
            # rather than a literal `%20`-less broken one.
            url = template.format(username=quote(username, safe=""))
            profile = SocialProfile(
                platform=platform,
                username=username,
                url=url,
                confidence=0.3,  # candidate until probed
            )
            if self.probe is not None:
                status = self.probe(url)
                if status is None:
                    # Unreachable: leave it unverified rather than claiming
                    # the profile does not exist.
                    profile.confidence = 0.2
                else:
                    profile.verified = status < 500 and status != 404
                    profile.confidence = 0.9 if profile.verified else 0.05
                    # 401/403 answer "there is something here but you may not
                    # see it" - present, just private. 404 is the real absence
                    # signal; 5xx is the server failing, which is not evidence
                    # either way, so it stays unverified.
                    if status < 500 and status in (401, 403):
                        profile.is_private = True
                    if status >= 500:
                        profile.verified = None
                        profile.confidence = 0.2
            results.append(profile)
        return results

    @staticmethod
    def extract_from_search_snippet(snippet: str, platform: str) -> Optional[SocialProfile]:
        """Parse a search-engine result snippet into a SocialProfile."""
        url_match = re.search(r"https?://[^\s]+", snippet)
        if not url_match:
            return None
        url = url_match.group(0).rstrip(".,)")
        username_match = re.search(r"/([^/?#]+)/?$", url)
        # No URL path segment (e.g. a bare domain) → fall back to the platform
        # name as a placeholder rather than an undefined name.
        username = username_match.group(1) if username_match else platform
        # Search-index snippets are observed data, so mark them verified.
        return SocialProfile(
            platform=platform,
            username=username,
            url=url,
            confidence=0.7,  # observed in search index
            verified=True,  # a search engine already resolved this URL
        )