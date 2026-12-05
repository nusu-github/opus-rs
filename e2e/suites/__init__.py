"""Deterministic registration of all 10 opus-rs opaque-box E2E test suites.

Importing this package registers all Tier 1-4 test cases into
``e2e.lib.harness.REGISTRY`` in deterministic order. Import errors are
intentionally never swallowed so any missing or broken suite module fails
loudly at discovery time.
"""

from __future__ import annotations

from e2e.suites import (
    test_f01_f05_core,
    test_f06_f10_q1_q2,
    test_f11_f16_simd_fp,
    test_f17_c_abi,
    test_f18_f21_container,
    test_f22_f24_dsp_enc_dec,
    test_f25_f26_info_rtp,
    test_f27_f28_ci_vec,
    test_tier3_pairwise,
    test_tier4_scenarios,
)

SUITE_MODULES = (
    test_f01_f05_core,
    test_f06_f10_q1_q2,
    test_f11_f16_simd_fp,
    test_f17_c_abi,
    test_f18_f21_container,
    test_f22_f24_dsp_enc_dec,
    test_f25_f26_info_rtp,
    test_f27_f28_ci_vec,
    test_tier3_pairwise,
    test_tier4_scenarios,
)

__all__ = [
    "SUITE_MODULES",
    "test_f01_f05_core",
    "test_f06_f10_q1_q2",
    "test_f11_f16_simd_fp",
    "test_f17_c_abi",
    "test_f18_f21_container",
    "test_f22_f24_dsp_enc_dec",
    "test_f25_f26_info_rtp",
    "test_f27_f28_ci_vec",
    "test_tier3_pairwise",
    "test_tier4_scenarios",
]
