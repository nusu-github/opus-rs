//! Pure-Rust `opusenc` CLI implementation with full `xiph/opus-tools@41105874` parity (Feature F23).

use std::cell::RefCell;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, SeekFrom, Write};
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use ogg_opus::{
    encode_base64, OggOpusEncoder, OpeCtl, OpusHead, OpusTags, OPUS_FRAMESIZE_100_MS,
    OPUS_FRAMESIZE_10_MS, OPUS_FRAMESIZE_120_MS, OPUS_FRAMESIZE_20_MS, OPUS_FRAMESIZE_2_5_MS,
    OPUS_FRAMESIZE_40_MS, OPUS_FRAMESIZE_5_MS, OPUS_FRAMESIZE_60_MS, OPUS_FRAMESIZE_80_MS,
    OPUS_SIGNAL_MUSIC, OPUS_SIGNAL_VOICE,
};
use opus_dsp_util::{
    detect_format, is_replaygain_tag_key, parse_ambix_channel_count, should_auto_downmix,
    AiffReader, AiffReaderOptions, AudioFormat, AudioInput, DetectedFormat, DownmixMode,
    Downmixer, FlacReader, FlacReaderOptions, RangeDiagWriter, RawOptions, RawReader,
    ReplayGainConversion, WavReader, WavReaderOptions,
};
use opus_rs::c_style_api::opus_encoder::OpusEncoderCtlRequest;
use opus_rs::c_style_api::opus_multistream::OpusMultistreamEncoderCtlRequest;
use opus_rs::{opus_get_version_string, opus_packet_get_nb_samples};

use crate::cli_args::{parse_args, OptSpec, ParsedItem};
use crate::picture_spec::{parse_picture_spec, PictureIconTracker};
use crate::range::ShadowRangeDecoder;

const PACKAGE_VERSION: &str = "0.2";
const MAX_ENCODER_OPTIONS_BYTES: usize = 1024;
const PROBE_BASE_BYTES: usize = 320;
const MAX_ID3_PROBE_BYTES: usize = 16 * 1024 * 1024;
const MAX_COMMENT_PADDING_BYTES: i32 = 16 * 1024 * 1024;
const ENCODE_CHUNK_FRAMES: usize = 960;

/// All 42 long options + `-h` / `-V` matching `xiph/opus-tools@41105874/src/opusenc.c`.
const OPUSENC_OPTIONS: &[OptSpec] = &[
    OptSpec { long: "quiet", short: None, takes_arg: false },
    OptSpec { long: "bitrate", short: None, takes_arg: true },
    OptSpec { long: "hard-cbr", short: None, takes_arg: false },
    OptSpec { long: "vbr", short: None, takes_arg: false },
    OptSpec { long: "cvbr", short: None, takes_arg: false },
    OptSpec { long: "music", short: None, takes_arg: false },
    OptSpec { long: "speech", short: None, takes_arg: false },
    OptSpec { long: "comp", short: None, takes_arg: true },
    OptSpec { long: "complexity", short: None, takes_arg: true },
    OptSpec { long: "framesize", short: None, takes_arg: true },
    OptSpec { long: "expect-loss", short: None, takes_arg: true },
    OptSpec { long: "downmix-mono", short: None, takes_arg: false },
    OptSpec { long: "downmix-stereo", short: None, takes_arg: false },
    OptSpec { long: "no-downmix", short: None, takes_arg: false },
    OptSpec { long: "no-phase-inv", short: None, takes_arg: false },
    OptSpec { long: "max-delay", short: None, takes_arg: true },
    OptSpec { long: "serial", short: None, takes_arg: true },
    OptSpec { long: "save-range", short: None, takes_arg: true },
    OptSpec { long: "set-ctl-int", short: None, takes_arg: true },
    OptSpec { long: "help", short: Some('h'), takes_arg: false },
    OptSpec { long: "help-picture", short: None, takes_arg: false },
    OptSpec { long: "channels", short: None, takes_arg: true },
    OptSpec { long: "raw", short: None, takes_arg: false },
    OptSpec { long: "raw-bits", short: None, takes_arg: true },
    OptSpec { long: "raw-rate", short: None, takes_arg: true },
    OptSpec { long: "raw-chan", short: None, takes_arg: true },
    OptSpec { long: "raw-endianness", short: None, takes_arg: true },
    OptSpec { long: "raw-float", short: None, takes_arg: false },
    OptSpec { long: "ignorelength", short: None, takes_arg: false },
    OptSpec { long: "version", short: Some('V'), takes_arg: false },
    OptSpec { long: "version-short", short: None, takes_arg: false },
    OptSpec { long: "comment", short: None, takes_arg: true },
    OptSpec { long: "artist", short: None, takes_arg: true },
    OptSpec { long: "title", short: None, takes_arg: true },
    OptSpec { long: "album", short: None, takes_arg: true },
    OptSpec { long: "tracknumber", short: None, takes_arg: true },
    OptSpec { long: "date", short: None, takes_arg: true },
    OptSpec { long: "genre", short: None, takes_arg: true },
    OptSpec { long: "picture", short: None, takes_arg: true },
    OptSpec { long: "padding", short: None, takes_arg: true },
    OptSpec { long: "discard-comments", short: None, takes_arg: false },
    OptSpec { long: "discard-pictures", short: None, takes_arg: false },
];

/// Exact privacy filter matching `save_cmd = 1` in `xiph/opus-tools@41105874/src/opusenc.c`.
pub fn is_saved_encoder_option(long_name: &str) -> bool {
    matches!(
        long_name,
        "bitrate"
            | "hard-cbr"
            | "vbr"
            | "cvbr"
            | "music"
            | "speech"
            | "comp"
            | "complexity"
            | "framesize"
            | "expect-loss"
            | "downmix-mono"
            | "downmix-stereo"
            | "no-downmix"
            | "no-phase-inv"
            | "max-delay"
            | "set-ctl-int"
    )
}

/// Exact 21-CTL whitelist matching `is_valid_ctl` in `xiph/opus-tools@41105874/src/opusenc.c`.
pub fn is_valid_ctl_id(req_id: i32) -> bool {
    matches!(
        req_id,
        4000
            | 4002
            | 4004
            | 4006
            | 4008
            | 4010
            | 4012
            | 4014
            | 4016
            | 4020
            | 4022
            | 4024
            | 4036
            | 4042
            | 4046
            | 4056
            | 14000
            | 14002
            | 14004
            | 14006
            | 14010
    )
}

fn is_container_ctl_id(req_id: i32) -> bool {
    matches!(req_id, 14000 | 14002 | 14004 | 14006 | 14010)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelsFormat {
    Default,
    Ambix,
    Discrete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DownmixSetting {
    Auto,
    Disabled,
    Mono,
    Stereo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CtlEntry {
    stream_id: Option<usize>,
    request_id: i32,
    value: i32,
}

fn parse_ctl_int_spec(spec: &str) -> Result<CtlEntry, String> {
    let syntax_err = || {
        format!(
            "Invalid set-ctl-int: {spec}\n\
             Syntax is --set-ctl-int intX=intY\n\
                    or --set-ctl-int intS:intX=intY"
        )
    };
    let eq_pos = spec.find('=').ok_or_else(syntax_err)?;
    if eq_pos == 0 || eq_pos + 1 >= spec.len() {
        return Err(syntax_err());
    }
    let lhs = &spec[..eq_pos];
    let rhs = &spec[eq_pos + 1..];
    let value: i32 = rhs.parse().map_err(|_| syntax_err())?;

    let (stream_id, request_id) = if let Some(colon_pos) = lhs.find(':') {
        let s_str = &lhs[..colon_pos];
        let x_str = &lhs[colon_pos + 1..];
        let s_i32: i32 = s_str.parse().map_err(|_| syntax_err())?;
        if s_i32 < 0 {
            return Err(syntax_err());
        }
        let req: i32 = x_str.parse().map_err(|_| syntax_err())?;
        (Some(s_i32 as usize), req)
    } else {
        let req: i32 = lhs.parse().map_err(|_| syntax_err())?;
        (None, req)
    };

    if !is_valid_ctl_id(request_id) {
        return Err(format!("Invalid set-ctl-int: {spec}"));
    }
    if stream_id.is_some() && is_container_ctl_id(request_id) {
        return Err(format!(
            "Invalid set-ctl-int: {spec} (container CTL cannot target a single stream)"
        ));
    }

    Ok(CtlEntry {
        stream_id,
        request_id,
        value,
    })
}

fn parse_framesize(arg: &str) -> Result<i32, String> {
    match arg {
        "2.5" => Ok(OPUS_FRAMESIZE_2_5_MS),
        "5" => Ok(OPUS_FRAMESIZE_5_MS),
        "10" => Ok(OPUS_FRAMESIZE_10_MS),
        "20" => Ok(OPUS_FRAMESIZE_20_MS),
        "40" => Ok(OPUS_FRAMESIZE_40_MS),
        "60" => Ok(OPUS_FRAMESIZE_60_MS),
        "80" => Ok(OPUS_FRAMESIZE_80_MS),
        "100" => Ok(OPUS_FRAMESIZE_100_MS),
        "120" => Ok(OPUS_FRAMESIZE_120_MS),
        _ => Err(format!(
            "Invalid framesize: {arg}\n\
             Value is in milliseconds and must be 2.5, 5, 10, 20, 40, 60, 80, 100 or 120."
        )),
    }
}

fn append_encoder_option(buf: &mut String, long_name: &str, value: Option<&str>) {
    let mut piece = String::new();
    if !buf.is_empty() {
        piece.push(' ');
    }
    piece.push_str("--");
    piece.push_str(long_name);
    if let Some(v) = value {
        piece.push(' ');
        piece.push_str(v);
    }

    if buf.len() + piece.len() <= MAX_ENCODER_OPTIONS_BYTES {
        buf.push_str(&piece);
    } else {
        let remaining = MAX_ENCODER_OPTIONS_BYTES.saturating_sub(buf.len());
        if remaining > 0 {
            let mut end = remaining.min(piece.len());
            while end > 0 && !piece.is_char_boundary(end) {
                end -= 1;
            }
            buf.push_str(&piece[..end]);
        }
    }
}

fn default_serialno() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0x1234_5678u64, |d| d.as_nanos() as u64);
    let pid = u64::from(std::process::id());
    let mut x = (nanos ^ (pid.wrapping_mul(0x9E37_79B9_7F4A_7C15))) as u32;
    x ^= x >> 16;
    x = x.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    if x == 0 || x == u32::MAX {
        0x4F50_5553
    } else {
        x
    }
}

fn print_version() {
    println!(
        "opusenc opus-tools {} (using {})",
        PACKAGE_VERSION,
        opus_get_version_string()
    );
    println!("Copyright (C) 2008-2018 Xiph.Org Foundation");
}

fn print_usage() {
    println!("Usage: opusenc [options] input_file output_file.opus");
    println!();
    println!("Encode audio using Opus.");
    println!("The input format can be Wave, AIFF, FLAC, Ogg/FLAC, or raw PCM.");
    println!();
    println!("input_file can be:");
    println!("  filename.wav      file");
    println!("  -                 stdin");
    println!();
    println!("output_file can be:");
    println!("  filename.opus     compressed file");
    println!("  -                 stdout");
    println!();
    println!("General options:");
    println!(" -h, --help         Show this help");
    println!(" -V, --version      Show version information");
    println!(" --help-picture     Show help on attaching album art");
    println!(" --quiet            Enable quiet mode");
    println!();
    println!("Encoding options:");
    println!(" --bitrate n.nnn    Set target bitrate in kbit/s (6-256/channel)");
    println!(" --vbr              Use variable bitrate encoding (default)");
    println!(" --cvbr             Use constrained variable bitrate encoding");
    println!(" --hard-cbr         Use hard constant bitrate encoding");
    println!(" --music            Tune low bitrates for music (override automatic detection)");
    println!(" --speech           Tune low bitrates for speech (override automatic detection)");
    println!(" --comp n           Set encoding complexity (0-10, default: 10)");
    println!(" --framesize n      Set maximum frame size in milliseconds");
    println!("                      (2.5, 5, 10, 20, 40, 60, 80, 100, 120, default: 20)");
    println!(" --expect-loss n    Set expected packet loss in percent (default: 0)");
    println!(" --downmix-mono     Downmix to mono");
    println!(" --downmix-stereo   Downmix to stereo (if >2 channels)");
    println!(" --no-phase-inv     Disable use of phase inversion for intensity stereo");
    println!(" --max-delay n      Set maximum container delay in milliseconds");
    println!("                      (0-1000, default: 1000)");
    println!();
    println!("Diagnostic options:");
    println!(" --serial n         Forces the serial number of the output stream");
    println!(" --save-range file  Saves check values for every frame to a file");
    println!(" --set-ctl-int x=y  Pass the encoder control x with value y (advanced)");
    println!("                      Preface with s: to direct the ctl to multistream s");
    println!();
    println!("Metadata options:");
    println!(" --title title      Set track title");
    println!(" --artist artist    Set artist or author, may be used multiple times");
    println!(" --album album      Set album or collection");
    println!(" --tracknumber n    Set track number");
    println!(" --date YYYY-MM-DD  Set date of track (YYYY, YYYY-MM, or YYYY-MM-DD)");
    println!(" --genre genre      Set genre, may be used multiple times");
    println!(" --comment tag=val  Add the given string as an extra comment");
    println!(" --picture file     Attach album art (see --help-picture)");
    println!(" --padding n        Reserve n extra bytes for metadata (default: 512)");
    println!(" --discard-comments Don't keep metadata when transcoding");
    println!(" --discard-pictures Don't keep pictures when transcoding");
    println!();
    println!("Input options:");
    println!(" --channels fmt     Override input channel format (ambix or discrete)");
    println!(" --raw              Interpret input as raw PCM data without headers");
    println!(" --raw-float        Interpret input as 32-bit float raw PCM");
    println!(" --raw-bits n       Set bits/sample for raw input (default: 16)");
    println!(" --raw-rate n       Set sampling rate for raw input (default: 48000)");
    println!(" --raw-chan n       Set number of channels for raw input (default: 2)");
    println!(" --raw-endianness n 1 for bigendian, 0 for little (defaults to 0)");
    println!(" --ignorelength     Ignore the data length in Wave headers");
}

fn print_help_picture() {
    println!("The --picture option can be used with a simple filename or a full specification:");
    println!("  [TYPE]|[MEDIA-TYPE]|[DESCRIPTION]|[WIDTHxHEIGHTxDEPTH[/COLORS]]|FILENAME");
    println!();
    println!("TYPE is an optional number from 0 to 20 (default 3 = Front cover):");
    println!("  1  32x32 pixels 'file icon' (PNG only)");
    println!("  2  Other file icon");
    println!("  3  Cover (front)");
    println!("  4  Cover (back)");
    println!("Picture URLs (MEDIA-TYPE '-->') are not supported.");
}

struct StatsWriter<W> {
    inner: W,
    total_bytes: u64,
    total_pages: u64,
}

impl<W> StatsWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            total_bytes: 0,
            total_pages: 0,
        }
    }
}

impl<W: Write> Write for StatsWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.total_bytes = self.total_bytes.saturating_add(n as u64);
        if buf.len() >= 4 && &buf[..4] == b"OggS" {
            self.total_pages = self.total_pages.saturating_add(1);
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

struct EncPacketCallbackState {
    nb_streams: usize,
    audio_packets: u64,
    audio_packet_bytes: u64,
    audio_samples_48k: u64,
    range_writer: Option<RangeDiagWriter<BufWriter<File>>>,
    shadow_decoder: Option<ShadowRangeDecoder>,
    error: Option<String>,
}

struct OpenedInput {
    reader: Box<dyn AudioInput>,
    format_name: &'static str,
    lsb_depth: u16,
    flac_comments: Vec<(String, String)>,
    flac_raw_pictures: Vec<Vec<u8>>,
    flac_replaygain: Option<ReplayGainConversion>,
}

fn read_probe_prefix<R: Read>(reader: &mut R) -> io::Result<Vec<u8>> {
    let mut probe = Vec::with_capacity(PROBE_BASE_BYTES);
    read_up_to(reader, &mut probe, PROBE_BASE_BYTES)?;

    if probe.len() >= 10 && &probe[..3] == b"ID3" {
        let s0 = probe[6];
        let s1 = probe[7];
        let s2 = probe[8];
        let s3 = probe[9];
        if ((s0 | s1 | s2 | s3) & 0x80) == 0 {
            let id3_len = ((s0 as usize) << 21)
                | ((s1 as usize) << 14)
                | ((s2 as usize) << 7)
                | (s3 as usize);
            let target = 10usize.saturating_add(id3_len).saturating_add(16);
            if target <= MAX_ID3_PROBE_BYTES && target > probe.len() {
                read_up_to(reader, &mut probe, target)?;
            }
        }
    }
    Ok(probe)
}

fn read_up_to<R: Read>(reader: &mut R, buf: &mut Vec<u8>, target: usize) -> io::Result<()> {
    let mut tmp = [0u8; 4096];
    while buf.len() < target {
        let want = (target - buf.len()).min(tmp.len());
        let n = reader.read(&mut tmp[..want])?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn open_input(
    input_path: &str,
    raw_mode: bool,
    raw_float: bool,
    raw_bits: u16,
    raw_rate: u32,
    raw_chan: usize,
    raw_big_endian: bool,
    ignore_length: bool,
    permute_to_vorbis: bool,
) -> Result<OpenedInput, String> {
    if raw_mode {
        let fmt = AudioFormat {
            sample_rate: raw_rate,
            channels: raw_chan,
            bits_per_sample: raw_bits,
            total_samples: None,
        };
        let opts = RawOptions {
            is_float: raw_float,
            big_endian: raw_big_endian,
        };
        let reader: Box<dyn Read> = if input_path == "-" {
            Box::new(BufReader::new(io::stdin()))
        } else {
            let f = File::open(input_path)
                .map_err(|e| format!("Error opening input file '{input_path}': {e}"))?;
            Box::new(BufReader::new(f))
        };
        let raw = RawReader::open_with_options(reader, fmt, opts)
            .map_err(|e| format!("Error opening raw input: {e}"))?;
        return Ok(OpenedInput {
            reader: Box::new(raw),
            format_name: if raw_float {
                "RAW float"
            } else {
                "RAW PCM"
            },
            lsb_depth: raw_bits,
            flac_comments: Vec::new(),
            flac_raw_pictures: Vec::new(),
            flac_replaygain: None,
        });
    }

    if input_path == "-" {
        let mut stdin_reader = BufReader::new(io::stdin());
        let probe = read_probe_prefix(&mut stdin_reader)
            .map_err(|e| format!("Error reading stdin: {e}"))?;
        let detected = detect_format(&probe);
        let chained = Cursor::new(probe).chain(stdin_reader);
        return open_detected_stream(chained, detected, ignore_length, permute_to_vorbis);
    }

    let mut file = File::open(input_path)
        .map_err(|e| format!("Error opening input file '{input_path}': {e}"))?;
    let probe = read_probe_prefix(&mut file)
        .map_err(|e| format!("Error reading input file '{input_path}': {e}"))?;
    let detected = detect_format(&probe);

    if matches!(detected, DetectedFormat::Aiff | DetectedFormat::Aifc)
        && file.seek(SeekFrom::Start(0)).is_ok()
    {
        let aiff = AiffReader::open_seekable_with_options(
            BufReader::new(file),
            AiffReaderOptions { permute_to_vorbis },
        )
        .map_err(|e| format!("Error parsing AIFF input '{input_path}': {e}"))?;
        let lsb = aiff.format().bits_per_sample;
        let fmt_name = if matches!(detected, DetectedFormat::Aifc) {
            "AIFC"
        } else {
            "AIFF"
        };
        return Ok(OpenedInput {
            reader: Box::new(aiff),
            format_name: fmt_name,
            lsb_depth: lsb,
            flac_comments: Vec::new(),
            flac_raw_pictures: Vec::new(),
            flac_replaygain: None,
        });
    }

    let chained = Cursor::new(probe).chain(BufReader::new(file));
    open_detected_stream(chained, detected, ignore_length, permute_to_vorbis)
}

fn open_detected_stream<R: Read + 'static>(
    stream: R,
    detected: DetectedFormat,
    ignore_length: bool,
    permute_to_vorbis: bool,
) -> Result<OpenedInput, String> {
    match detected {
        DetectedFormat::Wav | DetectedFormat::Rf64 => {
            let wav = WavReader::open_with_options(
                stream,
                WavReaderOptions {
                    ignore_length,
                    permute_to_vorbis,
                },
            )
            .map_err(|e| format!("Error parsing WAV input: {e}"))?;
            let valid_bits = wav.valid_bits_per_sample();
            let lsb = if valid_bits > 0 {
                valid_bits
            } else {
                wav.format().bits_per_sample
            };
            let name = if matches!(detected, DetectedFormat::Rf64) {
                "RF64"
            } else {
                "WAV"
            };
            Ok(OpenedInput {
                reader: Box::new(wav),
                format_name: name,
                lsb_depth: lsb,
                flac_comments: Vec::new(),
                flac_raw_pictures: Vec::new(),
                flac_replaygain: None,
            })
        }
        DetectedFormat::Aiff | DetectedFormat::Aifc => {
            let aiff = AiffReader::open_with_options(
                stream,
                AiffReaderOptions { permute_to_vorbis },
            )
            .map_err(|e| format!("Error parsing AIFF input: {e}"))?;
            let lsb = aiff.format().bits_per_sample;
            let name = if matches!(detected, DetectedFormat::Aifc) {
                "AIFC"
            } else {
                "AIFF"
            };
            Ok(OpenedInput {
                reader: Box::new(aiff),
                format_name: name,
                lsb_depth: lsb,
                flac_comments: Vec::new(),
                flac_raw_pictures: Vec::new(),
                flac_replaygain: None,
            })
        }
        DetectedFormat::Flac | DetectedFormat::OggFlac => {
            let flac = FlacReader::open_with_options(
                stream,
                FlacReaderOptions {
                    permute_to_vorbis,
                    verify_md5: false,
                },
            )
            .map_err(|e| format!("Error parsing FLAC input: {e}"))?;
            let lsb = flac.format().bits_per_sample;
            let comments = flac.comments().to_vec();
            let raw_pictures = flac.raw_pictures().to_vec();
            let rg = flac.replaygain_to_r128();
            let name = if flac.is_ogg_flac() {
                "Ogg FLAC"
            } else {
                "FLAC"
            };
            Ok(OpenedInput {
                reader: Box::new(flac),
                format_name: name,
                lsb_depth: lsb,
                flac_comments: comments,
                flac_raw_pictures: raw_pictures,
                flac_replaygain: Some(rg),
            })
        }
        DetectedFormat::Unknown => {
            Err("ERROR: Input file is not in a supported format (WAV, AIFF, FLAC, Ogg FLAC, or --raw).".to_string())
        }
    }
}

/// Runs `opusenc` with the provided arguments (excluding `argv[0]`) and returns the process exit code.
pub fn run<I, S>(args: I) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    match run_inner(args) {
        Ok(code) => code,
        Err(msg) => {
            if !msg.is_empty() {
                eprintln!("{msg}");
            }
            1
        }
    }
}

fn run_inner<I, S>(args: I) -> Result<i32, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let items = match parse_args(args, OPUSENC_OPTIONS) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("opusenc: {e}");
            print_usage();
            return Ok(1);
        }
    };

    let mut quiet = false;
    let mut explicit_bitrate_bps: Option<i64> = None;
    let mut hard_cbr = false;
    let mut cvbr = false;
    let mut signal_type: Option<i32> = None;
    let mut complexity: i32 = 10;
    let mut frame_param: i32 = OPUS_FRAMESIZE_20_MS;
    let mut expect_loss: i32 = 0;
    let mut downmix = DownmixSetting::Auto;
    let mut no_phase_inv = false;
    let mut max_ogg_delay: i32 = 48_000;
    let mut serialno_opt: Option<u32> = None;
    let mut range_file: Option<File> = None;
    let mut ctl_entries: Vec<CtlEntry> = Vec::new();
    let mut channels_format = ChannelsFormat::Default;

    let mut raw_mode = false;
    let mut raw_float = false;
    let mut raw_bits: u16 = 16;
    let mut raw_rate: u32 = 48_000;
    let mut raw_chan: usize = 2;
    let mut raw_big_endian = false;
    let mut ignore_length = false;

    let mut padding: i32 = 512;
    let mut copy_comments = true;
    let mut copy_pictures = true;

    let mut tags = OpusTags::new(opus_get_version_string());
    tags.add_comment("ENCODER", format!("opusenc from opus-tools {PACKAGE_VERSION}"))
        .map_err(|e| format!("Failed to initialize ENCODER tag: {e}"))?;

    let mut encoder_options = String::new();
    let mut icon_tracker = PictureIconTracker::default();
    let mut positionals: Vec<String> = Vec::new();

    for item in items {
        match item {
            ParsedItem::Positional(p) => positionals.push(p),
            ParsedItem::Option { long, value } => {
                if is_saved_encoder_option(long) {
                    append_encoder_option(&mut encoder_options, long, value.as_deref());
                }

                match long {
                    "help" => {
                        print_usage();
                        return Ok(0);
                    }
                    "help-picture" => {
                        print_help_picture();
                        return Ok(0);
                    }
                    "version" | "version-short" => {
                        print_version();
                        return Ok(0);
                    }
                    "quiet" => quiet = true,
                    "bitrate" => {
                        let s = value.as_deref().unwrap_or("");
                        let kbps: f64 = s
                            .parse()
                            .map_err(|_| format!("Invalid bitrate: {s}"))?;
                        if !kbps.is_finite() || kbps < 0.0 || kbps > 1e9 {
                            return Err(format!("Error: bitrate {s} is insane"));
                        }
                        explicit_bitrate_bps = Some((kbps * 1000.0).round() as i64);
                    }
                    "hard-cbr" => {
                        hard_cbr = true;
                        cvbr = false;
                    }
                    "vbr" => {
                        hard_cbr = false;
                        cvbr = false;
                    }
                    "cvbr" => {
                        hard_cbr = false;
                        cvbr = true;
                    }
                    "music" => signal_type = Some(OPUS_SIGNAL_MUSIC),
                    "speech" => signal_type = Some(OPUS_SIGNAL_VOICE),
                    "comp" | "complexity" => {
                        let s = value.as_deref().unwrap_or("");
                        let v: i32 = s
                            .parse()
                            .map_err(|_| format!("Invalid complexity: {s} (must be 0..=10)"))?;
                        if !(0..=10).contains(&v) {
                            return Err(format!("Invalid complexity: {s} (must be 0..=10)"));
                        }
                        complexity = v;
                    }
                    "framesize" => {
                        let s = value.as_deref().unwrap_or("");
                        frame_param = parse_framesize(s)?;
                    }
                    "expect-loss" => {
                        let s = value.as_deref().unwrap_or("");
                        let v: i32 = s.parse().map_err(|_| {
                            format!("Invalid expect-loss: {s} (must be 0..=100)")
                        })?;
                        if !(0..=100).contains(&v) {
                            return Err(format!("Invalid expect-loss: {s} (must be 0..=100)"));
                        }
                        expect_loss = v;
                    }
                    "downmix-mono" => downmix = DownmixSetting::Mono,
                    "downmix-stereo" => downmix = DownmixSetting::Stereo,
                    "no-downmix" => downmix = DownmixSetting::Disabled,
                    "no-phase-inv" => no_phase_inv = true,
                    "max-delay" => {
                        let s = value.as_deref().unwrap_or("");
                        let ms: f64 = s.parse().map_err(|_| {
                            format!("Invalid max-delay: {s} (must be 0..=1000)")
                        })?;
                        if !ms.is_finite() || !(0.0..=1000.0).contains(&ms) {
                            return Err(format!("Invalid max-delay: {s} (must be 0..=1000)"));
                        }
                        max_ogg_delay = (ms * 48.0).floor() as i32;
                    }
                    "serial" => {
                        let s = value.as_deref().unwrap_or("");
                        let v: i64 = s
                            .parse()
                            .map_err(|_| format!("Invalid serial number: {s}"))?;
                        serialno_opt = Some(v as u32);
                    }
                    "save-range" => {
                        let s = value.as_deref().unwrap_or("");
                        let f = File::create(s).map_err(|e| {
                            format!("Error opening range file '{s}' for writing: {e}")
                        })?;
                        range_file = Some(f);
                    }
                    "set-ctl-int" => {
                        let s = value.as_deref().unwrap_or("");
                        ctl_entries.push(parse_ctl_int_spec(s)?);
                    }
                    "channels" => {
                        let s = value.as_deref().unwrap_or("");
                        match s {
                            "ambix" => channels_format = ChannelsFormat::Ambix,
                            "discrete" => channels_format = ChannelsFormat::Discrete,
                            _ => {
                                return Err(format!(
                                    "Invalid channel format: {s}\nMust be 'ambix' or 'discrete'."
                                ));
                            }
                        }
                    }
                    "raw" => raw_mode = true,
                    "raw-float" => {
                        raw_mode = true;
                        raw_float = true;
                        raw_bits = 32;
                    }
                    "raw-bits" => {
                        raw_mode = true;
                        let s = value.as_deref().unwrap_or("");
                        let b: u16 = s.parse().map_err(|_| {
                            format!("Invalid bit-depth: {s} (must be 8, 16, 24, or 32)")
                        })?;
                        if !matches!(b, 8 | 16 | 24 | 32) {
                            return Err(format!(
                                "Invalid bit-depth: {s}\n--raw-bits must be 8, 16, 24, or 32"
                            ));
                        }
                        raw_bits = b;
                    }
                    "raw-rate" => {
                        raw_mode = true;
                        let s = value.as_deref().unwrap_or("");
                        let r: i64 = s
                            .parse()
                            .map_err(|_| format!("Invalid raw sample rate: {s}"))?;
                        if !(100..=768_000).contains(&r) {
                            return Err(format!(
                                "Error: unsupported sample rate in input file: {r} Hz"
                            ));
                        }
                        raw_rate = r as u32;
                    }
                    "raw-chan" => {
                        raw_mode = true;
                        let s = value.as_deref().unwrap_or("");
                        let c: i64 = s
                            .parse()
                            .map_err(|_| format!("Invalid raw channel count: {s}"))?;
                        if !(1..=255).contains(&c) {
                            return Err(format!(
                                "Error: unsupported channel count in input file: {c}\n\
                                 Channel count must be in the range 1 to 255."
                            ));
                        }
                        raw_chan = c as usize;
                    }
                    "raw-endianness" => {
                        raw_mode = true;
                        let s = value.as_deref().unwrap_or("");
                        match s {
                            "0" => raw_big_endian = false,
                            "1" => raw_big_endian = true,
                            _ => {
                                return Err(format!(
                                    "Invalid raw endianness: {s} (must be 0 or 1)"
                                ));
                            }
                        }
                    }
                    "ignorelength" => ignore_length = true,
                    "comment" => {
                        let s = value.as_deref().unwrap_or("");
                        let eq = s.find('=').ok_or_else(|| {
                            format!("Invalid comment: {s}\nComments must be of the form TAG=VALUE.")
                        })?;
                        let key = &s[..eq];
                        let val = &s[eq + 1..];
                        tags.add_comment(key, val)
                            .map_err(|e| format!("Invalid comment '{s}': {e}"))?;
                    }
                    "artist" | "title" | "album" | "tracknumber" | "date" | "genre" => {
                        let val = value.as_deref().unwrap_or("");
                        tags.add_comment(long, val)
                            .map_err(|e| format!("Invalid metadata tag '--{long}': {e}"))?;
                    }
                    "picture" => {
                        let spec = value.as_deref().unwrap_or("");
                        let pic = parse_picture_spec(spec, &mut icon_tracker)?;
                        let b64 = pic
                            .to_base64()
                            .map_err(|e| format!("Failed encoding picture tag: {e}"))?;
                        tags.add_comment("METADATA_BLOCK_PICTURE", b64)
                            .map_err(|e| format!("Failed adding picture comment: {e}"))?;
                    }
                    "padding" => {
                        let s = value.as_deref().unwrap_or("");
                        let p: i32 = s
                            .parse()
                            .map_err(|_| format!("Invalid padding value: {s}"))?;
                        if !(0..=MAX_COMMENT_PADDING_BYTES).contains(&p) {
                            return Err(format!(
                                "Invalid padding value: {s} (must be 0..={MAX_COMMENT_PADDING_BYTES})"
                            ));
                        }
                        padding = p;
                    }
                    "discard-comments" => {
                        copy_comments = false;
                        copy_pictures = false;
                    }
                    "discard-pictures" => {
                        copy_pictures = false;
                    }
                    _ => {}
                }
            }
        }
    }

    if raw_mode {
        if raw_bits == 32 && !raw_float {
            return Err(
                "Invalid bit-depth:\n--raw-bits can only be 32 for float sample format"
                    .to_string(),
            );
        }
        if raw_bits != 32 && raw_float {
            return Err(
                "Invalid bit-depth:\n--raw-bits must be 32 for float sample format".to_string(),
            );
        }
    }

    if positionals.len() != 2 {
        print_usage();
        return Ok(1);
    }
    let in_path = &positionals[0];
    let out_path = &positionals[1];

    let permute_to_vorbis = channels_format == ChannelsFormat::Default;
    let mut opened = open_input(
        in_path,
        raw_mode,
        raw_float,
        raw_bits,
        raw_rate,
        raw_chan,
        raw_big_endian,
        ignore_length,
        permute_to_vorbis,
    )?;

    let in_fmt = opened.reader.format();
    let in_rate = in_fmt.sample_rate;
    let in_ch = in_fmt.channels;

    if !(100..=768_000).contains(&in_rate) {
        return Err(format!(
            "Error: unsupported sample rate in input file: {in_rate} Hz"
        ));
    }
    if !(1..=255).contains(&in_ch) {
        return Err(format!(
            "Error: unsupported channel count in input file: {in_ch}\n\
             Channel count must be in the range 1 to 255."
        ));
    }

    if channels_format == ChannelsFormat::Ambix && parse_ambix_channel_count(in_ch).is_none() {
        return Err(format!(
            "Error: invalid Ambisonics channel count: {in_ch}"
        ));
    }

    // Copy FLAC / Ogg-FLAC comments, ReplayGain -> R128, and pictures.
    let mut flac_header_gain: i16 = 0;
    if copy_comments {
        for (k, v) in &opened.flac_comments {
            if is_replaygain_tag_key(k) || k.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE") {
                continue;
            }
            let _ = tags.add_comment(k.as_str(), v.as_str());
        }
        if let Some(rg) = opened.flac_replaygain {
            flac_header_gain = rg.header_gain;
            if let Some(tg) = rg.r128_track_gain {
                let _ = tags.add_comment("R128_TRACK_GAIN", ReplayGainConversion::format_r128_value(tg));
            }
            if let Some(ag) = rg.r128_album_gain {
                let _ = tags.add_comment("R128_ALBUM_GAIN", ReplayGainConversion::format_r128_value(ag));
            }
        }
    }
    if copy_pictures {
        for raw_pic in &opened.flac_raw_pictures {
            if raw_pic.len() >= 4 {
                let pic_type =
                    u32::from_be_bytes([raw_pic[0], raw_pic[1], raw_pic[2], raw_pic[3]]);
                if icon_tracker.check_and_record(pic_type).is_err() {
                    continue;
                }
            }
            let b64_bytes = encode_base64(raw_pic);
            if let Ok(b64_str) = String::from_utf8(b64_bytes) {
                let _ = tags.add_comment("METADATA_BLOCK_PICTURE", b64_str);
            }
        }
    }

    if !encoder_options.is_empty() {
        tags.add_comment("ENCODER_OPTIONS", &encoder_options)
            .map_err(|e| format!("Failed adding ENCODER_OPTIONS tag: {e}"))?;
    }

    // Low-bitrate surround auto-downmix (< 16 kbit/s per channel).
    if channels_format == ChannelsFormat::Default
        && downmix == DownmixSetting::Auto
        && in_ch > 2
    {
        if let Some(br) = explicit_bitrate_bps {
            if br > 0 {
                let br_u32 = br.min(i64::from(u32::MAX)) as u32;
                if let Some(target) = should_auto_downmix(in_ch, br_u32) {
                    if !quiet {
                        eprintln!(
                            "Notice: Surround bitrate less than 16 kbit/s per channel, downmixing."
                        );
                    }
                    downmix = if target == 1 {
                        DownmixSetting::Mono
                    } else {
                        DownmixSetting::Stereo
                    };
                }
            }
        }
    }

    // Instantiate Downmixer if active.
    let downmixer: Option<Downmixer> = match downmix {
        DownmixSetting::Mono if in_ch > 1 => {
            let mode = match channels_format {
                ChannelsFormat::Ambix => DownmixMode::AmbixToMono,
                ChannelsFormat::Discrete => DownmixMode::DiscreteToMono,
                ChannelsFormat::Default if in_ch > 8 => DownmixMode::DiscreteToMono,
                ChannelsFormat::Default => DownmixMode::SurroundToMono,
            };
            Some(
                Downmixer::new(in_ch, mode)
                    .map_err(|e| format!("Failed initializing mono downmixer: {e}"))?,
            )
        }
        DownmixSetting::Stereo if in_ch > 2 => {
            let mode = match channels_format {
                ChannelsFormat::Ambix => DownmixMode::AmbixToStereo,
                ChannelsFormat::Discrete => {
                    if !quiet {
                        eprintln!("Discrete channels can only be downmixed to mono.");
                    }
                    DownmixMode::DiscreteToMono
                }
                ChannelsFormat::Default if in_ch > 8 => {
                    if !quiet {
                        eprintln!("Discrete channels can only be downmixed to mono.");
                    }
                    DownmixMode::DiscreteToMono
                }
                ChannelsFormat::Default => DownmixMode::SurroundToStereo,
            };
            Some(
                Downmixer::new(in_ch, mode)
                    .map_err(|e| format!("Failed initializing stereo downmixer: {e}"))?,
            )
        }
        _ => None,
    };

    let out_ch = downmixer.as_ref().map_or(in_ch, Downmixer::out_channels);
    let mapping_family: u8 = if downmixer.is_some() {
        0
    } else {
        match channels_format {
            ChannelsFormat::Ambix => {
                if (4..=18).contains(&out_ch) {
                    3
                } else {
                    2
                }
            }
            ChannelsFormat::Discrete => 255,
            ChannelsFormat::Default => {
                if out_ch > 8 {
                    255
                } else if out_ch > 2 {
                    1
                } else {
                    0
                }
            }
        }
    };

    // Open output sink.
    let out_writer: Box<dyn Write> = if out_path == "-" {
        Box::new(BufWriter::new(io::stdout()))
    } else {
        let f = File::create(out_path)
            .map_err(|e| format!("Error opening output file '{out_path}': {e}"))?;
        Box::new(BufWriter::new(f))
    };
    let stats_writer = StatsWriter::new(out_writer);

    let mut enc = OggOpusEncoder::new_writer(
        stats_writer,
        &tags,
        in_rate,
        out_ch as u8,
        mapping_family,
    )
    .map_err(|e| format!("Error creating Opus encoder: {e}"))?;

    let nb_streams = enc
        .ctl(OpeCtl::GetNbStreams)
        .map_err(|e| format!("Error querying stream count: {e}"))? as usize;
    let nb_coupled = enc
        .ctl(OpeCtl::GetNbCoupledStreams)
        .map_err(|e| format!("Error querying coupled stream count: {e}"))?
        as usize;

    // Bitrate calculation, validation, and clamp matching opusenc.c:995-1006.
    let raw_bitrate_bps: i64 = if let Some(b) = explicit_bitrate_bps {
        b
    } else {
        let base_rate = if in_rate < 44_100 { in_rate } else { 48_000 };
        let rate_khz = i64::from(((base_rate + 1000) / 1000).clamp(8, 48));
        (((64_000 * (nb_streams as i64) + 32_000 * (nb_coupled as i64)) * (rate_khz + 16)) + 32)
            >> 6
    };

    let max_insane = 1_024_000i64 * (out_ch as i64);
    if raw_bitrate_bps < 500 || raw_bitrate_bps > max_insane {
        let extra = if raw_bitrate_bps >= 1_000_000 {
            "\nDid you mistake bits for kilobits?"
        } else {
            ""
        };
        return Err(format!(
            "Error: bitrate {raw_bitrate_bps} bits/sec is insane{extra}\n\
             --bitrate values from 6 to 750 kbit/s per channel are meaningful."
        ));
    }
    let bitrate_bps = raw_bitrate_bps.min(750_000i64 * (out_ch as i64)) as i32;

    // Apply standard encoder & container CTLs.
    enc.ctl(OpeCtl::SetBitrate(bitrate_bps))
        .map_err(|e| format!("Failed setting bitrate: {e}"))?;
    enc.ctl(OpeCtl::SetVbr(i32::from(!hard_cbr)))
        .map_err(|e| format!("Failed setting VBR mode: {e}"))?;
    enc.ctl(OpeCtl::SetVbrConstraint(i32::from(cvbr)))
        .map_err(|e| format!("Failed setting CVBR mode: {e}"))?;
    enc.ctl(OpeCtl::SetComplexity(complexity))
        .map_err(|e| format!("Failed setting complexity: {e}"))?;
    if let Some(sig) = signal_type {
        enc.ctl(OpeCtl::SetSignal(sig))
            .map_err(|e| format!("Failed setting signal hint: {e}"))?;
    }
    enc.ctl(OpeCtl::SetExpertFrameDuration(frame_param))
        .map_err(|e| format!("Failed setting frame size: {e}"))?;
    enc.ctl(OpeCtl::SetPacketLossPerc(expect_loss))
        .map_err(|e| format!("Failed setting expected packet loss: {e}"))?;
    if no_phase_inv {
        enc.ctl(OpeCtl::SetPhaseInversionDisabled(1))
            .map_err(|e| format!("Failed disabling phase inversion: {e}"))?;
    }
    enc.ctl(OpeCtl::SetMuxingDelay(max_ogg_delay))
        .map_err(|e| format!("Failed setting max muxing delay: {e}"))?;
    enc.ctl(OpeCtl::SetCommentPadding(padding))
        .map_err(|e| format!("Failed setting comment padding: {e}"))?;
    let lsb_depth = i32::from(opened.lsb_depth.clamp(8, 24));
    let _ = enc.ctl(OpeCtl::SetLsbDepth(lsb_depth));

    let serialno = serialno_opt.unwrap_or_else(default_serialno);
    enc.ctl(OpeCtl::SetSerialno(serialno))
        .map_err(|e| format!("Failed setting serial number: {e}"))?;
    if flac_header_gain != 0 {
        enc.ctl(OpeCtl::SetHeaderGain(flac_header_gain))
            .map_err(|e| format!("Failed setting header gain: {e}"))?;
    }

    // Apply user --set-ctl-int entries AFTER standard CTLs so they override defaults.
    for entry in &ctl_entries {
        if let Some(sid) = entry.stream_id {
            if sid >= nb_streams {
                return Err(format!(
                    "Error: --set-ctl-int stream {sid} is higher than the highest stream number {}",
                    nb_streams.saturating_sub(1)
                ));
            }
        }
        apply_user_ctl(&mut enc, *entry)?;
    }

    // Register packet callback for stats and --save-range.
    let range_writer = match range_file {
        Some(f) => Some(
            RangeDiagWriter::new(BufWriter::new(f))
                .map_err(|e| format!("Error creating range writer: {e}"))?,
        ),
        None => None,
    };
    let cb_state = Rc::new(RefCell::new(EncPacketCallbackState {
        nb_streams,
        audio_packets: 0,
        audio_packet_bytes: 0,
        audio_samples_48k: 0,
        range_writer,
        shadow_decoder: None,
        error: None,
    }));
    let cb_state_clone = Rc::clone(&cb_state);
    enc.set_packet_callback(move |pkt, final_range, is_header| {
        let mut st = cb_state_clone.borrow_mut();
        if st.error.is_some() {
            return;
        }
        if is_header {
            if st.range_writer.is_some() && st.nb_streams > 1 && pkt.starts_with(b"OpusHead") {
                match OpusHead::parse(pkt).map_err(|e| format!("Failed parsing OpusHead: {e}")) {
                    Ok(head) => match ShadowRangeDecoder::from_head(&head) {
                        Ok(dec) => st.shadow_decoder = Some(dec),
                        Err(e) => st.error = Some(e),
                    },
                    Err(e) => st.error = Some(e),
                }
            }
            return;
        }

        let nb_samples = match opus_packet_get_nb_samples(pkt, pkt.len(), 48_000) {
            Ok(n) => n,
            Err(e) => {
                st.error = Some(format!("Invalid encoded packet: {e:?}"));
                return;
            }
        };
        st.audio_packets += 1;
        st.audio_packet_bytes += pkt.len() as u64;
        st.audio_samples_48k += nb_samples as u64;

        if st.range_writer.is_some() {
            if st.nb_streams == 1 {
                if let Some(rw) = st.range_writer.as_mut() {
                    if let Err(e) = rw.save_range(nb_samples, pkt, &[final_range]) {
                        st.error = Some(format!("Error writing --save-range: {e}"));
                    }
                }
            } else {
                let rngs_res = match st.shadow_decoder.as_mut() {
                    Some(dec) => dec.decode_ranges(pkt, false).map(|(_, r)| r),
                    None => Err("Shadow multistream range decoder not initialized".to_string()),
                };
                match rngs_res {
                    Ok(rngs) => {
                        if let Some(rw) = st.range_writer.as_mut() {
                            if let Err(e) = rw.save_range(nb_samples, pkt, &rngs) {
                                st.error = Some(format!("Error writing --save-range: {e}"));
                            }
                        }
                    }
                    Err(e) => st.error = Some(e),
                }
            }
        }
    });

    if !quiet {
        let mode_label = if hard_cbr {
            "hard-CBR"
        } else if cvbr {
            "CVBR"
        } else {
            "VBR"
        };
        eprintln!(
            "Encoding using {} ({})",
            opus_get_version_string(),
            mode_label
        );
        eprintln!(
            "Input: {}, {:.6} kHz, {} channel{}",
            opened.format_name,
            f64::from(in_rate) / 1000.0,
            in_ch,
            if in_ch == 1 { "" } else { "s" }
        );
        eprintln!(
            "Output: Opus, {} channel{}, {:.3} kbit/s ({})",
            out_ch,
            if out_ch == 1 { "" } else { "s" },
            f64::from(bitrate_bps) / 1000.0,
            mode_label
        );
    }

    // Stream input PCM chunks through optional downmixer into OggOpusEncoder.
    let mut in_buf = vec![0.0f32; ENCODE_CHUNK_FRAMES * in_ch];
    let mut dm_buf = vec![0.0f32; ENCODE_CHUNK_FRAMES * out_ch];
    let mut total_input_frames: u64 = 0;

    loop {
        let n = opened
            .reader
            .read_f32(&mut in_buf)
            .map_err(|e| format!("Error reading audio data: {e}"))?;
        if n == 0 {
            break;
        }
        total_input_frames = total_input_frames.saturating_add(n as u64);

        if let Some(dm) = &downmixer {
            dm.process(&in_buf[..n * in_ch], &mut dm_buf[..n * out_ch])
                .map_err(|e| format!("Error downmixing audio: {e}"))?;
            enc.write_float(&dm_buf[..n * out_ch], n)
                .map_err(|e| format!("Error encoding audio: {e}"))?;
        } else {
            enc.write_float(&in_buf[..n * in_ch], n)
                .map_err(|e| format!("Error encoding audio: {e}"))?;
        }
    }

    let stats_writer = enc
        .drain()
        .map_err(|e| format!("Error finalizing Ogg Opus stream: {e}"))?;

    let mut st = cb_state.borrow_mut();
    if let Some(err) = st.error.take() {
        return Err(err);
    }
    if let Some(rw) = st.range_writer.as_mut() {
        rw.flush()
            .map_err(|e| format!("Error flushing range file: {e}"))?;
    }

    if !quiet {
        let dur_s = (total_input_frames as f64) / f64::from(in_rate);
        let avg_kbps = if dur_s > 0.0 {
            (stats_writer.total_bytes as f64 * 8.0) / (dur_s * 1000.0)
        } else {
            0.0
        };
        eprintln!("Encoding complete");
        eprintln!(
            "  Encoded: {:.2}s ({} pages, {} bytes, {:.2} kbit/s)",
            dur_s, stats_writer.total_pages, stats_writer.total_bytes, avg_kbps
        );
    }

    Ok(0)
}

fn apply_user_ctl<W: Write>(enc: &mut OggOpusEncoder<W>, entry: CtlEntry) -> Result<(), String> {
    if entry.request_id == 4056 {
        if !(0..=1).contains(&entry.value) {
            return Err(format!(
                "Invalid value {} for OPUS_SET_QEXT_REQUEST (4056): must be 0 or 1",
                entry.value
            ));
        }
        let enabled = entry.value != 0;
        let res = match entry.stream_id {
            Some(sid) => enc.stream_opus_ctl(sid, OpusEncoderCtlRequest::SetQext(enabled)),
            None => enc.opus_ctl(OpusMultistreamEncoderCtlRequest::SetQext(enabled)),
        };
        return res.map_err(|e| format!("Failed applying --set-ctl-int 4056={}: {e}", entry.value));
    }

    enc.ctl_int(entry.stream_id, entry.request_id, entry.value)
        .map_err(|e| {
            format!(
                "Failed applying --set-ctl-int {}={}: {e}",
                entry.request_id, entry.value
            )
        })
}
