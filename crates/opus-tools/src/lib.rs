#![forbid(unsafe_code)]

//! Pure-Rust `opus-tools` CLI suite (`opusenc`, `opusdec`, `opusinfo`, `opusrtp`).
//!
//! M1b skeleton. Full CLI parity with `xiph/opus-tools@41105874` lands in M6 (`F23`-`F26`).

use core::fmt;

pub use ogg_core::OggError;
pub use ogg_opus::OggOpusError;
pub use opus_dsp_util::DspUtilError;
pub use opus_rs::OpusError;
pub use opus_rtp::RtpError;

#[derive(Debug)]
pub enum ToolsError {
    Opus(OpusError),
    Ogg(OggError),
    OggOpus(OggOpusError),
    Rtp(RtpError),
    DspUtil(DspUtilError),
    Io(std::io::Error),
    Unimplemented(&'static str),
}

impl fmt::Display for ToolsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Opus(e) => write!(f, "Opus error: {e}"),
            Self::Ogg(e) => write!(f, "Ogg error: {e}"),
            Self::OggOpus(e) => write!(f, "Ogg Opus error: {e}"),
            Self::Rtp(e) => write!(f, "RTP error: {e}"),
            Self::DspUtil(e) => write!(f, "DSP utility error: {e}"),
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Unimplemented(tool) => {
                write!(f, "{tool}: unimplemented in M1b skeleton (scheduled for M6)")
            }
        }
    }
}

impl std::error::Error for ToolsError {}

impl From<OpusError> for ToolsError {
    fn from(err: OpusError) -> Self {
        Self::Opus(err)
    }
}

impl From<OggError> for ToolsError {
    fn from(err: OggError) -> Self {
        Self::Ogg(err)
    }
}

impl From<OggOpusError> for ToolsError {
    fn from(err: OggOpusError) -> Self {
        Self::OggOpus(err)
    }
}

impl From<RtpError> for ToolsError {
    fn from(err: RtpError) -> Self {
        Self::Rtp(err)
    }
}

impl From<DspUtilError> for ToolsError {
    fn from(err: DspUtilError) -> Self {
        Self::DspUtil(err)
    }
}

impl From<std::io::Error> for ToolsError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

pub fn exit_unimplemented(tool: &'static str) -> ! {
    eprintln!("{}", ToolsError::Unimplemented(tool));
    std::process::exit(1);
}
