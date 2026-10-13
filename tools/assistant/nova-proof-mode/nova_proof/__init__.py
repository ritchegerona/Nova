"""Proof Mode for NOVA: check a finished task against evidence before saying "done"."""
from .core import ProofError, finish, load_receipt, start
from .dashboard import to_dashboard
from .speech import say

__all__ = ["ProofError", "finish", "load_receipt", "say", "start", "to_dashboard"]
