"""Deterministic PCM signal generators, packers, and audio analysis oracles.

Pure Python 3.12 standard library only. Zero global PRNG mutation.
"""

from __future__ import annotations

import math
import struct
from collections.abc import Sequence

STANDARD_RATES: tuple[int, ...] = (
    8000,
    12000,
    16000,
    22050,
    24000,
    32000,
    44100,
    48000,
    88200,
    96000,
)

SURROUND_5_1_FREQS: tuple[float, ...] = (220.0, 330.0, 440.0, 80.0, 550.0, 660.0)
SURROUND_7_1_FREQS: tuple[float, ...] = (
    220.0,
    330.0,
    440.0,
    80.0,
    550.0,
    660.0,
    770.0,
    880.0,
)


def _lcg_next(state: int) -> int:
    """Deterministic 32-bit LCG step."""
    return (1664525 * state + 1013904223) & 0xFFFFFFFF


def _validate_gen_args(rate: int, num_frames: int, channels: int) -> None:
    if rate <= 0:
        raise ValueError(f"rate must be > 0, got {rate}")
    if num_frames < 0:
        raise ValueError(f"num_frames must be >= 0, got {num_frames}")
    if channels < 1 or channels > 255:
        raise ValueError(f"channels must be in 1..=255, got {channels}")


def ambix_channel_count(order: int, non_diegetic: bool = False) -> int:
    """Return RFC 8486 Ambisonics channel count C = (1 + order)^2 + 2*j."""
    if order < 1 or order > 14:
        raise ValueError(f"Ambisonics order must be in 1..=14, got {order}")
    return (1 + order) ** 2 + (2 if non_diegetic else 0)


def gen_sine(
    rate: int,
    num_frames: int,
    channels: int = 2,
    base_freq: float = 440.0,
    ch_step_hz: float = 110.0,
    amp: float = 0.5,
    freqs: Sequence[float] | None = None,
    phase: float = 0.0,
) -> list[float]:
    """Generate interleaved per-channel sine tones.

    Channel c receives amp * sin(2*pi*f_c*n/rate + phase), where f_c is
    freqs[c] if provided else (base_freq + c * ch_step_hz).
    """
    _validate_gen_args(rate, num_frames, channels)
    if freqs is not None:
        if len(freqs) != channels:
            raise ValueError(
                f"len(freqs)={len(freqs)} must equal channels={channels}"
            )
        ch_freqs = [float(f) for f in freqs]
    else:
        ch_freqs = [base_freq + c * ch_step_hz for c in range(channels)]

    two_pi_over_rate = (2.0 * math.pi) / float(rate)
    omegas = [two_pi_over_rate * f for f in ch_freqs]
    out = [0.0] * (num_frames * channels)
    for n in range(num_frames):
        base_idx = n * channels
        for c in range(channels):
            out[base_idx + c] = amp * math.sin(omegas[c] * n + phase)
    return out


def gen_chord(
    rate: int,
    num_frames: int,
    channels: int = 2,
    freqs: Sequence[float] = (261.6256, 329.6276, 391.9954, 523.2511),
    amp: float = 0.6,
    phase_step: float = 0.25,
) -> list[float]:
    """Generate an equal-weight harmonic chord normalized to peak `amp`."""
    _validate_gen_args(rate, num_frames, channels)
    if not freqs:
        raise ValueError("freqs must be non-empty")

    two_pi_over_rate = (2.0 * math.pi) / float(rate)
    omegas = [two_pi_over_rate * float(f) for f in freqs]
    out = [0.0] * (num_frames * channels)
    max_val = 0.0
    for n in range(num_frames):
        base_idx = n * channels
        for c in range(channels):
            ch_phase = c * phase_step
            acc = 0.0
            for w in omegas:
                acc += math.sin(w * n + ch_phase)
            out[base_idx + c] = acc
            a = abs(acc)
            if a > max_val:
                max_val = a

    if max_val > 0.0:
        scale = amp / max_val
        for i in range(len(out)):
            out[i] *= scale
    return out


def gen_chirp(
    rate: int,
    num_frames: int,
    channels: int = 1,
    f0: float = 100.0,
    f1: float | None = None,
    amp: float = 0.5,
) -> list[float]:
    """Generate a linear frequency sweep from f0 to f1 across the duration."""
    _validate_gen_args(rate, num_frames, channels)
    target_f1 = min(0.45 * rate, 20000.0) if f1 is None else float(f1)
    duration = max(num_frames / float(rate), 1e-9)
    slope = (target_f1 - float(f0)) / duration
    inv_rate = 1.0 / float(rate)
    two_pi = 2.0 * math.pi

    out = [0.0] * (num_frames * channels)
    for n in range(num_frames):
        t = n * inv_rate
        phase = two_pi * (f0 * t + 0.5 * slope * t * t)
        val = amp * math.sin(phase)
        base_idx = n * channels
        for c in range(channels):
            out[base_idx + c] = val
    return out


def gen_speech_like(
    rate: int,
    num_frames: int,
    channels: int = 1,
    seed: int = 1,
    amp: float = 0.6,
) -> list[float]:
    """Generate deterministic speech-like waveform with voiced, fricative, and silence spans.

    Cycle of 600 ms:
      - [0 ms, 250 ms): 130 Hz glottal harmonics shaped by 3 formant envelopes (500/1500/2500 Hz)
      - [250 ms, 350 ms): LCG fricative burst
      - [350 ms, 600 ms): exact 0.0 digital silence (cleanly triggers SILK VAD/DTX/CNG)
    """
    _validate_gen_args(rate, num_frames, channels)
    state = (seed & 0xFFFFFFFF) or 1
    voiced_len = max(1, int(round(0.250 * rate)))
    fric_len = max(1, int(round(0.100 * rate)))
    sil_len = max(1, int(round(0.250 * rate)))
    cycle_len = voiced_len + fric_len + sil_len

    inv_rate = 1.0 / float(rate)
    two_pi = 2.0 * math.pi
    f0 = 130.0
    formants = ((500.0, 1.0), (1500.0, 0.55), (2500.0, 0.30))

    mono = [0.0] * num_frames
    max_val = 0.0
    for n in range(num_frames):
        pos = n % cycle_len
        t = n * inv_rate
        if pos < voiced_len:
            # Smooth raised-cosine onset/offset envelope (10 ms)
            ramp = max(1, int(round(0.010 * rate)))
            if pos < ramp:
                env = 0.5 * (1.0 - math.cos(math.pi * pos / ramp))
            elif pos >= voiced_len - ramp:
                env = 0.5 * (1.0 - math.cos(math.pi * (voiced_len - 1 - pos) / ramp))
            else:
                env = 1.0
            glottal = (
                0.60 * math.sin(two_pi * f0 * t)
                + 0.30 * math.sin(two_pi * 2.0 * f0 * t)
                + 0.15 * math.sin(two_pi * 3.0 * f0 * t)
            )
            formant_sum = 0.0
            for f_hz, weight in formants:
                if f_hz < 0.45 * rate:
                    formant_sum += weight * math.sin(two_pi * f_hz * t)
            sample = env * (0.45 * glottal + 0.55 * glottal * (0.5 + 0.5 * formant_sum))
        elif pos < voiced_len + fric_len:
            state = _lcg_next(state)
            noise = ((state >> 8) / 8388608.0) - 1.0
            sample = 0.25 * noise
        else:
            sample = 0.0

        mono[n] = sample
        a = abs(sample)
        if a > max_val:
            max_val = a

    scale = (amp / max_val) if max_val > 0.0 else 0.0
    out = [0.0] * (num_frames * channels)
    for n in range(num_frames):
        val = mono[n] * scale
        base_idx = n * channels
        for c in range(channels):
            out[base_idx + c] = val
    return out


def gen_impulse(
    rate: int,
    num_frames: int,
    channels: int = 1,
    impulse_frame: int | None = None,
    amp: float = 0.8,
) -> list[float]:
    """Generate exact digital silence except a single impulse sample at `impulse_frame`."""
    _validate_gen_args(rate, num_frames, channels)
    out = [0.0] * (num_frames * channels)
    if num_frames == 0:
        return out
    idx = (num_frames // 2) if impulse_frame is None else impulse_frame
    if idx < 0 or idx >= num_frames:
        raise ValueError(
            f"impulse_frame={idx} out of range 0..{num_frames - 1}"
        )
    base_idx = idx * channels
    for c in range(channels):
        out[base_idx + c] = float(amp)
    return out


def gen_silence(rate: int, num_frames: int, channels: int = 2) -> list[float]:
    """Generate exact digital silence (0.0)."""
    _validate_gen_args(rate, num_frames, channels)
    return [0.0] * (num_frames * channels)


def gen_overshoot(
    rate: int,
    num_frames: int,
    channels: int = 2,
    freq: float = 440.0,
    peak: float = 2.0,
) -> list[float]:
    """Generate an unclamped sine spanning [-peak, +peak] (default [-2.0, +2.0])."""
    _validate_gen_args(rate, num_frames, channels)
    two_pi_f_over_r = (2.0 * math.pi * freq) / float(rate)
    out = [0.0] * (num_frames * channels)
    for n in range(num_frames):
        val = peak * math.sin(two_pi_f_over_r * n)
        base_idx = n * channels
        for c in range(channels):
            out[base_idx + c] = val
    return out


def gen_ambix(
    order: int,
    non_diegetic: bool,
    rate: int,
    num_frames: int,
    azimuth_rad: float = 0.6,
    freq: float = 440.0,
    amp: float = 0.4,
) -> list[float]:
    """Generate RFC 8486 ACN/SN3D Ambisonics PCM (+ optional 2 non-diegetic stereo channels)."""
    ambix_ch = (1 + order) ** 2
    total_ch = ambix_channel_count(order, non_diegetic=non_diegetic)
    _validate_gen_args(rate, num_frames, total_ch)

    weights = [0.0] * ambix_ch
    weights[0] = 1.0  # W
    if ambix_ch > 1:
        weights[1] = math.sin(azimuth_rad)  # Y
    if ambix_ch > 2:
        weights[2] = 0.0  # Z
    if ambix_ch > 3:
        weights[3] = math.cos(azimuth_rad)  # X
    for acn in range(4, ambix_ch):
        degree = math.isqrt(acn)
        weights[acn] = math.cos(acn * azimuth_rad) / (1.0 + degree)

    two_pi_over_rate = (2.0 * math.pi) / float(rate)
    w_main = two_pi_over_rate * freq
    w_nd_l = two_pi_over_rate * 770.0
    w_nd_r = two_pi_over_rate * 880.0

    out = [0.0] * (num_frames * total_ch)
    for n in range(num_frames):
        s = amp * math.sin(w_main * n)
        base_idx = n * total_ch
        for acn in range(ambix_ch):
            out[base_idx + acn] = s * weights[acn]
        if non_diegetic:
            out[base_idx + ambix_ch] = amp * math.sin(w_nd_l * n)
            out[base_idx + ambix_ch + 1] = amp * math.sin(w_nd_r * n)
    return out


def gen_multichannel_tones(
    rate: int,
    num_frames: int,
    channels: int,
    freqs: Sequence[float] | None = None,
    base_freq: float = 220.0,
    step_hz: float = 110.0,
    amp: float = 0.4,
) -> list[float]:
    """Generate distinct per-channel sine tones for arbitrary channel counts."""
    return gen_sine(
        rate=rate,
        num_frames=num_frames,
        channels=channels,
        base_freq=base_freq,
        ch_step_hz=step_hz,
        amp=amp,
        freqs=freqs,
    )


def gen_surround_5_1(
    rate: int,
    num_frames: int,
    amp: float = 0.4,
    freqs: Sequence[float] = SURROUND_5_1_FREQS,
) -> tuple[list[float], tuple[float, ...]]:
    """Generate 6-channel 5.1 distinct-frequency tones (WAV order: FL, FR, FC, LFE, BL, BR)."""
    freq_tuple = tuple(float(f) for f in freqs)
    if len(freq_tuple) != 6:
        raise ValueError(f"5.1 requires 6 frequencies, got {len(freq_tuple)}")
    samples = gen_sine(
        rate=rate,
        num_frames=num_frames,
        channels=6,
        amp=amp,
        freqs=freq_tuple,
    )
    return samples, freq_tuple


def gen_surround_7_1(
    rate: int,
    num_frames: int,
    amp: float = 0.4,
    freqs: Sequence[float] = SURROUND_7_1_FREQS,
) -> tuple[list[float], tuple[float, ...]]:
    """Generate 8-channel 7.1 distinct-frequency tones (WAV order: FL, FR, FC, LFE, BL, BR, SL, SR)."""
    freq_tuple = tuple(float(f) for f in freqs)
    if len(freq_tuple) != 8:
        raise ValueError(f"7.1 requires 8 frequencies, got {len(freq_tuple)}")
    samples = gen_sine(
        rate=rate,
        num_frames=num_frames,
        channels=8,
        amp=amp,
        freqs=freq_tuple,
    )
    return samples, freq_tuple


def gen_discrete_multichannel(
    rate: int,
    num_frames: int,
    channels: int = 10,
    base_freq: float = 200.0,
    step_hz: float = 100.0,
    amp: float = 0.4,
) -> tuple[list[float], tuple[float, ...]]:
    """Generate discrete multichannel (default 10ch) distinct-frequency tones."""
    freq_tuple = tuple(base_freq + c * step_hz for c in range(channels))
    samples = gen_sine(
        rate=rate,
        num_frames=num_frames,
        channels=channels,
        amp=amp,
        freqs=freq_tuple,
    )
    return samples, freq_tuple


def float_to_int_samples(samples: Sequence[float], bits: int) -> list[int]:
    """Quantize normalized float samples in [-1.0, +1.0] to signed integers (8/16/24-bit)."""
    if bits == 8:
        return [max(-128, min(127, int(round(x * 127.0)))) for x in samples]
    if bits == 16:
        return [max(-32768, min(32767, int(round(x * 32767.0)))) for x in samples]
    if bits == 24:
        return [
            max(-8388608, min(8388607, int(round(x * 8388607.0)))) for x in samples
        ]
    raise ValueError(f"Unsupported integer bit depth for float_to_int_samples: {bits}")


def int_to_float_samples(ints: Sequence[int], bits: int) -> list[float]:
    """Convert signed integer samples (8/16/24-bit) back to normalized floats."""
    if bits == 8:
        return [v / 128.0 for v in ints]
    if bits == 16:
        return [v / 32768.0 for v in ints]
    if bits == 24:
        return [v / 8388608.0 for v in ints]
    raise ValueError(f"Unsupported integer bit depth for int_to_float_samples: {bits}")


def pack_pcm(
    samples: Sequence[float],
    bits: int,
    is_float: bool = False,
    endian: str = "<",
    unsigned_8bit: bool = True,
) -> bytes:
    """Pack float samples to 8/16/24-bit integer PCM or 32-bit IEEE float (unclamped)."""
    if endian not in ("<", ">"):
        raise ValueError(f"endian must be '<' or '>', got {endian!r}")

    if is_float:
        if bits != 32:
            raise ValueError(f"Float PCM requires bits=32, got {bits}")
        if not samples:
            return b""
        return struct.pack(f"{endian}{len(samples)}f", *samples)

    if bits == 8:
        if unsigned_8bit:
            return bytes(
                max(0, min(255, int(round(x * 128.0)) + 128)) for x in samples
            )
        vals = [max(-128, min(127, int(round(x * 127.0)))) for x in samples]
        return struct.pack(f"{len(vals)}b", *vals) if vals else b""

    if bits == 16:
        vals = [max(-32768, min(32767, int(round(x * 32767.0)))) for x in samples]
        return struct.pack(f"{endian}{len(vals)}h", *vals) if vals else b""

    if bits == 24:
        buf = bytearray(len(samples) * 3)
        byteorder = "little" if endian == "<" else "big"
        for i, x in enumerate(samples):
            v = max(-8388608, min(8388607, int(round(x * 8388607.0))))
            off = i * 3
            buf[off : off + 3] = v.to_bytes(3, byteorder, signed=True)
        return bytes(buf)

    raise ValueError(f"Unsupported PCM format: bits={bits}, is_float={is_float}")


def unpack_pcm(
    data: bytes,
    bits: int,
    is_float: bool = False,
    endian: str = "<",
    unsigned_8bit: bool = True,
) -> list[float]:
    """Unpack 8/16/24-bit integer PCM or 32-bit IEEE float bytes to float samples."""
    if endian not in ("<", ">"):
        raise ValueError(f"endian must be '<' or '>', got {endian!r}")

    if is_float:
        if bits != 32:
            raise ValueError(f"Float PCM requires bits=32, got {bits}")
        if len(data) % 4 != 0:
            raise ValueError(f"32-bit float PCM length {len(data)} not divisible by 4")
        count = len(data) // 4
        return list(struct.unpack(f"{endian}{count}f", data)) if count else []

    if bits == 8:
        if unsigned_8bit:
            return [(b - 128) / 128.0 for b in data]
        count = len(data)
        return (
            [v / 127.0 for v in struct.unpack(f"{count}b", data)] if count else []
        )

    if bits == 16:
        if len(data) % 2 != 0:
            raise ValueError(f"16-bit PCM length {len(data)} not divisible by 2")
        count = len(data) // 2
        return (
            [v / 32767.0 for v in struct.unpack(f"{endian}{count}h", data)]
            if count
            else []
        )

    if bits == 24:
        if len(data) % 3 != 0:
            raise ValueError(f"24-bit PCM length {len(data)} not divisible by 3")
        byteorder = "little" if endian == "<" else "big"
        count = len(data) // 3
        out = [0.0] * count
        for i in range(count):
            off = i * 3
            v = int.from_bytes(data[off : off + 3], byteorder, signed=True)
            out[i] = v / 8388607.0
        return out

    raise ValueError(f"Unsupported PCM format: bits={bits}, is_float={is_float}")


def deinterleave(samples: Sequence[float], channels: int) -> list[list[float]]:
    """Split interleaved PCM into per-channel sample lists."""
    if channels < 1:
        raise ValueError(f"channels must be >= 1, got {channels}")
    if len(samples) % channels != 0:
        raise ValueError(
            f"len(samples)={len(samples)} not divisible by channels={channels}"
        )
    return [list(samples[c::channels]) for c in range(channels)]


def interleave(channel_lists: Sequence[Sequence[float]]) -> list[float]:
    """Interleave equal-length per-channel sample lists into a flat PCM list."""
    if not channel_lists:
        return []
    channels = len(channel_lists)
    num_frames = len(channel_lists[0])
    for idx, ch in enumerate(channel_lists):
        if len(ch) != num_frames:
            raise ValueError(
                f"Channel {idx} length {len(ch)} != channel 0 length {num_frames}"
            )
    out = [0.0] * (num_frames * channels)
    for n in range(num_frames):
        base_idx = n * channels
        for c in range(channels):
            out[base_idx + c] = float(channel_lists[c][n])
    return out


def rms(ch_samples: Sequence[float]) -> float:
    """Compute root-mean-square amplitude of a single-channel sample sequence."""
    if not ch_samples:
        return 0.0
    total = 0.0
    for x in ch_samples:
        total += x * x
    return math.sqrt(total / len(ch_samples))


def peak_abs(ch_samples: Sequence[float]) -> float:
    """Compute maximum absolute sample amplitude."""
    if not ch_samples:
        return 0.0
    return max(abs(x) for x in ch_samples)


def goertzel_magnitude(
    ch_samples: Sequence[float],
    rate: int,
    target_hz: float,
) -> float:
    """Compute normalized single-frequency Goertzel DFT amplitude (~A for A*sin)."""
    n = len(ch_samples)
    if n == 0:
        return 0.0
    if rate <= 0:
        raise ValueError(f"rate must be > 0, got {rate}")
    w = (2.0 * math.pi * target_hz) / float(rate)
    coeff = 2.0 * math.cos(w)
    s_prev = 0.0
    s_prev2 = 0.0
    for x in ch_samples:
        s = x + coeff * s_prev - s_prev2
        s_prev2 = s_prev
        s_prev = s
    power = s_prev * s_prev + s_prev2 * s_prev2 - coeff * s_prev * s_prev2
    if power <= 0.0:
        return 0.0
    return (2.0 * math.sqrt(power)) / float(n)


def dominant_frequency(
    ch_samples: Sequence[float],
    rate: int,
    candidates: Sequence[float] | None = None,
    f_min: float = 50.0,
    f_max: float | None = None,
    step_hz: float = 10.0,
) -> tuple[float, float]:
    """Identify dominant frequency (Hz) and its Goertzel amplitude.

    If `candidates` is supplied, evaluates only those frequencies.
    Otherwise performs a coarse grid scan over [f_min, f_max] followed by 1 Hz refinement.
    """
    if not ch_samples:
        return (0.0, 0.0)
    if candidates is not None:
        if not candidates:
            raise ValueError("candidates must be non-empty when provided")
        best_f = float(candidates[0])
        best_m = -1.0
        for f in candidates:
            m = goertzel_magnitude(ch_samples, rate, float(f))
            if m > best_m:
                best_m = m
                best_f = float(f)
        return (best_f, max(0.0, best_m))

    hi = min(0.45 * rate, 8000.0) if f_max is None else float(f_max)
    if hi <= f_min or step_hz <= 0.0:
        raise ValueError(f"Invalid frequency scan bounds: [{f_min}, {hi}] step={step_hz}")

    # Window for coarse scan so long buffers remain fast in pure Python
    scan_slice = ch_samples[:4096] if len(ch_samples) > 4096 else ch_samples
    best_f = f_min
    best_m = -1.0
    f = float(f_min)
    while f <= hi + 1e-9:
        m = goertzel_magnitude(scan_slice, rate, f)
        if m > best_m:
            best_m = m
            best_f = f
        f += step_hz

    # Fine 1 Hz refinement around best coarse frequency on fuller window
    refine_slice = ch_samples[:16384] if len(ch_samples) > 16384 else ch_samples
    fine_lo = max(f_min, best_f - step_hz)
    fine_hi = min(hi, best_f + step_hz)
    fine_step = min(1.0, step_hz / 4.0)
    best_fine_f = best_f
    best_fine_m = -1.0
    f = fine_lo
    while f <= fine_hi + 1e-9:
        m = goertzel_magnitude(refine_slice, rate, f)
        if m > best_fine_m:
            best_fine_m = m
            best_fine_f = f
        f += fine_step

    return (best_fine_f, max(0.0, best_fine_m))


def cross_correlation(
    ref: Sequence[float],
    test: Sequence[float],
    lag: int = 0,
) -> float:
    """Compute normalized cross-correlation between ref[i] and test[i + lag]."""
    n_ref = len(ref)
    n_test = len(test)
    if lag >= 0:
        r_start = 0
        t_start = lag
    else:
        r_start = -lag
        t_start = 0
    overlap = min(n_ref - r_start, n_test - t_start)
    if overlap <= 0:
        return 0.0

    dot = 0.0
    e_ref = 0.0
    e_test = 0.0
    for i in range(overlap):
        rv = ref[r_start + i]
        tv = test[t_start + i]
        dot += rv * tv
        e_ref += rv * rv
        e_test += tv * tv
    denom = math.sqrt(e_ref * e_test)
    if denom == 0.0:
        return 1.0 if (e_ref == 0.0 and e_test == 0.0) else 0.0
    return dot / denom


def aligned_correlation_and_snr(
    ref: Sequence[float],
    test: Sequence[float],
    max_lag: int = 480,
) -> tuple[int, float, float]:
    """Find best integer lag in [-max_lag..+max_lag] maximizing correlation.

    Returns (best_lag, normalized_correlation, snr_db).
    Positive lag means `test` is delayed relative to `ref` (test[i + lag] ~ ref[i]).
    """
    n_ref = len(ref)
    n_test = len(test)
    if n_ref == 0 or n_test == 0:
        return (0, 0.0, float("-inf"))
    if max_lag < 0:
        raise ValueError(f"max_lag must be >= 0, got {max_lag}")

    effective_max_lag = min(max_lag, max(n_ref, n_test) - 1)

    # Locate peak indices (handles impulses accurately and centers window on active energy)
    peak_r_idx = max(range(n_ref), key=lambda i: abs(ref[i]))
    peak_t_idx = max(range(n_test), key=lambda i: abs(test[i]))

    if min(n_ref, n_test) <= 4096:
        best_lag = 0
        best_corr = -2.0
        for lag in range(-effective_max_lag, effective_max_lag + 1):
            c = cross_correlation(ref, test, lag)
            if c > best_corr:
                best_corr = c
                best_lag = lag
    else:
        # Active-window lag search (centered around peak energy) + peak-delta candidate
        win_half = 1024
        r_lo = max(0, min(peak_r_idx - win_half, n_ref - 2 * win_half))
        r_hi = min(n_ref, r_lo + 2 * win_half)
        sub_ref = ref[r_lo:r_hi]
        t_lo = max(0, r_lo - effective_max_lag)
        t_hi = min(n_test, r_hi + effective_max_lag)
        sub_test = test[t_lo:t_hi]
        base_shift = r_lo - t_lo

        best_lag = 0
        best_corr = -2.0
        for lag in range(-effective_max_lag, effective_max_lag + 1):
            c = cross_correlation(sub_ref, sub_test, lag + base_shift)
            if c > best_corr:
                best_corr = c
                best_lag = lag

        # Also evaluate exact peak-alignment lag and refine +/-8 on full signal
        candidates = set(
            range(
                max(-effective_max_lag, best_lag - 8),
                min(effective_max_lag, best_lag + 8) + 1,
            )
        )
        peak_delta = peak_t_idx - peak_r_idx
        if -effective_max_lag <= peak_delta <= effective_max_lag:
            for d in range(-2, 3):
                cand = peak_delta + d
                if -effective_max_lag <= cand <= effective_max_lag:
                    candidates.add(cand)

        best_corr = -2.0
        for lag in sorted(candidates):
            c = cross_correlation(ref, test, lag)
            if c > best_corr:
                best_corr = c
                best_lag = lag

    # Compute exact correlation and SNR on full overlapping region at best_lag
    if best_lag >= 0:
        r_start = 0
        t_start = best_lag
    else:
        r_start = -best_lag
        t_start = 0
    overlap = min(n_ref - r_start, n_test - t_start)
    if overlap <= 0:
        return (best_lag, 0.0, float("-inf"))

    sig_energy = 0.0
    err_energy = 0.0
    dot = 0.0
    test_energy = 0.0
    for i in range(overlap):
        rv = ref[r_start + i]
        tv = test[t_start + i]
        diff = rv - tv
        sig_energy += rv * rv
        err_energy += diff * diff
        dot += rv * tv
        test_energy += tv * tv

    denom = math.sqrt(sig_energy * test_energy)
    corr = (
        (dot / denom)
        if denom > 0.0
        else (1.0 if (sig_energy == 0.0 and test_energy == 0.0) else 0.0)
    )
    if err_energy == 0.0:
        snr_db = float("inf") if sig_energy > 0.0 else 0.0
    elif sig_energy == 0.0:
        snr_db = float("-inf")
    else:
        snr_db = 10.0 * math.log10(sig_energy / err_energy)

    return (best_lag, corr, snr_db)


def max_abs_delta(
    ch_samples: Sequence[float],
    start: int = 0,
    end: int | None = None,
) -> float:
    """Compute maximum |x[i] - x[i-1]| within [start:end] (click/seam discontinuity oracle)."""
    n = len(ch_samples)
    hi = n if end is None else min(n, end)
    lo = max(0, start)
    if hi - lo < 2:
        return 0.0
    best = 0.0
    prev = ch_samples[lo]
    for i in range(lo + 1, hi):
        cur = ch_samples[i]
        d = abs(cur - prev)
        if d > best:
            best = d
        prev = cur
    return best


def check_silence_tail(
    ch_samples: Sequence[float],
    tail_samples: int,
    max_rms: float = 1e-4,
    max_peak: float = 1e-3,
) -> tuple[bool, float, float]:
    """Verify the final `tail_samples` of a channel are silent within RMS/peak bounds.

    Returns (is_silent, tail_rms, tail_peak).
    """
    if tail_samples <= 0 or not ch_samples:
        return (True, 0.0, 0.0)
    tail = ch_samples[-tail_samples:]
    t_rms = rms(tail)
    t_peak = peak_abs(tail)
    return (t_rms <= max_rms and t_peak <= max_peak, t_rms, t_peak)
