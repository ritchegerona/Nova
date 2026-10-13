"""Office skills for NOVA that work across many files and project folders."""
from .errors import OfficeError
from .folders import apply_moves, overview, plan_moves, search
from .letters import mail_merge
from .reading import read
from .tables import combine, compare

__all__ = ["OfficeError", "apply_moves", "combine", "compare", "mail_merge", "overview",
           "plan_moves", "read", "search"]
