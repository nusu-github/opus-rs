"""Shared libraries for the opus-rs opaque-box E2E test suite.

Always exports `harness` and `probes`. Optional pure-Python generator/oracle
submodules (`pcm`, `wav`, `aiff`, `flac`, `images`, `ogg`, `ogg_opus`, `rtp_pcap`)
are re-exported when present without masking internal import errors.
"""

from __future__ import annotations

import importlib
from types import ModuleType

from . import harness, probes

_OPTIONAL_SUBMODULES: tuple[str, ...] = (
    "pcm",
    "wav",
    "aiff",
    "flac",
    "images",
    "ogg",
    "ogg_opus",
    "rtp_pcap",
)

__all__: list[str] = ["harness", "probes"]

for _mod_name in _OPTIONAL_SUBMODULES:
    _full_name = f"{__name__}.{_mod_name}"
    try:
        _mod: ModuleType = importlib.import_module(_full_name)
    except ModuleNotFoundError as _exc:
        if _exc.name == _full_name:
            continue
        raise
    globals()[_mod_name] = _mod
    __all__.append(_mod_name)
