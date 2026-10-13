"""Daily learning for NOVA: keep only lessons that proven work supports."""
from .core import Learning, LearningError
from .speech import say_day

__all__ = ["Learning", "LearningError", "say_day"]
