"""Opaque-box E2E test suite package for opus-rs (Option R1).

Python 3.12+ standard library only; zero third-party dependencies.
"""

from __future__ import annotations

import tempfile
from pathlib import Path

__version__ = "1.0.0"

REPO_ROOT: Path = Path(__file__).resolve().parent.parent

ALL_FEATURES: tuple[str, ...] = tuple(f"F{i:02d}" for i in range(1, 29))
VALID_TIERS: tuple[int, ...] = (1, 2, 3, 4)

DEFAULT_RUST_BIN_DIR: Path = REPO_ROOT / "target" / "release"
DEFAULT_C_REF_DIR: Path = REPO_ROOT / "tools" / "reference" / "bin"
DEFAULT_VECTORS_DIR: Path = REPO_ROOT / "tools" / "reference" / "opus_newvectors"
DEFAULT_CARGO_TARGET_DIR: Path = (
    Path(tempfile.gettempdir()) / "opus_rs_e2e_cargo_target"
)

STANDARD_LEAN_AXIOMS: frozenset[str] = frozenset(
    {"propext", "Classical.choice", "Quot.sound"}
)

__all__ = [
    "__version__",
    "REPO_ROOT",
    "ALL_FEATURES",
    "VALID_TIERS",
    "DEFAULT_RUST_BIN_DIR",
    "DEFAULT_C_REF_DIR",
    "DEFAULT_VECTORS_DIR",
    "DEFAULT_CARGO_TARGET_DIR",
    "STANDARD_LEAN_AXIOMS",
]
