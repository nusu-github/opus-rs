#![forbid(unsafe_code)]

//! Pure-Rust DSP utilities and audio I/O for `opus-tools`.
//!
//! M1b skeleton locking Interface Contract 4. Full implementation lands in M6 (`F22`).

use core::fmt;
use std::marker::PhantomData;

#[derive(Debug)]
pub enum DspUtilError {
    InvalidChannels(usize),
    InvalidSampleRate(u32),
    UnsupportedFormat,
    MalformedHeader,
    Io(std::io::Error),
    Unimplemented,
}

impl fmt::Display for DspUtilError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidChannels(c) => write!(f, "invalid channel count {c}"),
            Self::InvalidSampleRate(r) => write!(f, "invalid sample rate {r} Hz"),
            Self::UnsupportedFormat => f.write_str("unsupported audio format"),
            Self::MalformedHeader => f.write_str("malformed audio container header"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Unimplemented => {
                f.write_str("opus-dsp-util operation unimplemented (scheduled for M6)")
            }
        }
    }
}

impl std::error::Error for DspUtilError {}

impl From<std::io::Error> for DspUtilError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: usize,
    pub bits_per_sample: u16,
    pub total_samples: Option<u64>,
}

#[derive(Debug)]
pub struct SincResampler {
    _private: (),
}

impl SincResampler {
    pub fn new(
        _channels: usize,
        _in_rate: u32,
        _out_rate: u32,
        _quality: u8,
    ) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    pub fn process_interleaved(
        &mut self,
        _input: &[f32],
        _output: &mut [f32],
    ) -> Result<(usize, usize), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownmixMode {
    SurroundToStereo,
    SurroundToMono,
    AmbixToStereo,
    AmbixToMono,
    DiscreteToMono,
}

#[derive(Debug)]
pub struct Downmixer {
    _private: (),
}

impl Downmixer {
    pub fn new(_in_channels: usize, _mode: DownmixMode) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    pub fn process(&self, _input: &[f32], _output: &mut [f32]) -> Result<usize, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct NoiseShapedDither {
    _private: (),
}

impl NoiseShapedDither {
    pub fn new(_channels: usize, _sample_rate: u32) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    pub fn dither_to_i16(
        &mut self,
        _input: &[f32],
        _output: &mut [i16],
    ) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

pub trait AudioInput {
    fn format(&self) -> AudioFormat;
    fn read_f32(&mut self, buf: &mut [f32]) -> Result<usize, DspUtilError>;
}

#[derive(Debug)]
pub struct WavReader<R> {
    format: AudioFormat,
    _reader: PhantomData<R>,
}

impl<R> WavReader<R> {
    pub fn open(_reader: R) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

impl<R> AudioInput for WavReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_f32(&mut self, _buf: &mut [f32]) -> Result<usize, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct AiffReader<R> {
    format: AudioFormat,
    _reader: PhantomData<R>,
}

impl<R> AiffReader<R> {
    pub fn open(_reader: R) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

impl<R> AudioInput for AiffReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_f32(&mut self, _buf: &mut [f32]) -> Result<usize, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct FlacReader<R> {
    format: AudioFormat,
    _reader: PhantomData<R>,
}

impl<R> FlacReader<R> {
    pub fn open(_reader: R) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

impl<R> AudioInput for FlacReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_f32(&mut self, _buf: &mut [f32]) -> Result<usize, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct RawReader<R> {
    format: AudioFormat,
    _reader: PhantomData<R>,
}

impl<R> RawReader<R> {
    pub fn open(_reader: R, _format: AudioFormat) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

impl<R> AudioInput for RawReader<R> {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn read_f32(&mut self, _buf: &mut [f32]) -> Result<usize, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

pub trait AudioOutput {
    fn write_f32(&mut self, buf: &[f32]) -> Result<(), DspUtilError>;
    fn write_i16(&mut self, buf: &[i16]) -> Result<(), DspUtilError>;
    fn finalize(self) -> Result<(), DspUtilError>;
}

#[derive(Debug)]
pub struct WavWriter<W> {
    _writer: PhantomData<W>,
}

impl<W> WavWriter<W> {
    pub fn new(_writer: W, _format: AudioFormat) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

impl<W> AudioOutput for WavWriter<W> {
    fn write_f32(&mut self, _buf: &[f32]) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    fn write_i16(&mut self, _buf: &[i16]) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    fn finalize(self) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct RawWriter<W> {
    _writer: PhantomData<W>,
}

impl<W> RawWriter<W> {
    pub fn new(_writer: W) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

impl<W> AudioOutput for RawWriter<W> {
    fn write_f32(&mut self, _buf: &[f32]) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    fn write_i16(&mut self, _buf: &[i16]) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    fn finalize(self) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

#[derive(Debug)]
pub struct RangeDiagWriter<W> {
    _writer: PhantomData<W>,
}

impl<W> RangeDiagWriter<W> {
    pub fn new(_writer: W) -> Result<Self, DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }

    pub fn write_frame(
        &mut self,
        _frame_bytes: usize,
        _final_range: u32,
        _toc: u8,
    ) -> Result<(), DspUtilError> {
        Err(DspUtilError::Unimplemented)
    }
}

pub fn wav_permute_matrix(_channels: usize) -> Result<&'static [usize], DspUtilError> {
    Err(DspUtilError::Unimplemented)
}
