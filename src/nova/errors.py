"""Custom exception hierarchy for nova modules."""


class NOVAError(Exception):
    """Base exception for all nova errors."""


class AuditError(NOVAError):
    """Raised when a network audit operation fails."""


class DeviceParseError(AuditError):
    """Raised when a device entry cannot be parsed from raw output."""