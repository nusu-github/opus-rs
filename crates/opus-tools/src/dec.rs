//! Pure-Rust `opusdec` CLI implementation with full `xiph/opus-tools@41105874` parity (Feature F24).

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};

use ogg_opus::{GainType, OggOpusFile, OpusHead, OpusTags};
use opus_dsp_util::{
    quantize_i16_no_dither, AudioFormat, AudioOutput, NoiseShapedDither, RawWriter, SincResampler,
    WavWriter, WavWriterOptions,
};
use opus_rs::{opus_get_version_string, opus_pcm_soft_clip};

use crate::cli_args::{parse_args, OptSpec, ParsedItem};
use crate::range::{write_ranges_from_reader_with_loss, RangeTeeReader, DEFAULT_PLC_SEED};
use crate::url::parse_file_url;

const PACKAGE_VERSION: &str = "0.2";
const OPUS_RATE: u32 = 48_000;
const RESAMPLER_QUALITY: u8 = 5;
const RESAMPLE_OUT_FRAMES: usize = 4096;

/// All 12 long options + `-h` / `-V` matching `xiph/opus-tools@41105874/src/opusdec.c`.
const OPUSDEC_OPTIONS: &[OptSpec] = &[
    OptSpec { long: "help", short: Some('h'), takes_arg: false },
    OptSpec { long: "version", short: Some('V'), takes_arg: false },
    OptSpec { long: "version-short", short: None, takes_arg: false },
    OptSpec { long: "quiet", short: None, takes_arg: false },
    OptSpec { long: "rate", short: None, takes_arg: true },
    OptSpec { long: "force-stereo", short: None, takes_arg: false },
    OptSpec { long: "gain", short: None, takes_arg: true },
    OptSpec { long: "no-dither", short: None, takes_arg: false },
    OptSpec { long: "float", short: None, takes_arg: false },
    OptSpec { long: "force-wav", short: None, takes_arg: false },
    OptSpec { long: "packet-loss", short: None, takes_arg: true },
    OptSpec { long: "save-range", short: None, takes_arg: true },
];

fn print_version() {
    println!(
        "opusdec opus-tools {} (using {})",
        PACKAGE_VERSION,
        opus_get_version_string()
    );
    println!("Copyright (C) 2008-2018 Xiph.Org Foundation");
}

fn print_usage() {
    println!("Usage: opusdec [options] input_file.opus [output_file]");
    println!();
    println!("Decode input_file.opus (RFC 7845 Ogg Opus) to wave or raw PCM.");
    println!();
    println!("input_file can be:");
    println!("  filename.opus      regular file or file: URL");
    println!("  -                  stdin");
    println!();
    println!("output_file can be:");
    println!("  filename.wav       Wave file");
    println!("  filename.*         raw PCM file");
    println!("  -                  stdout");
    println!();
    println!("Options:");
    println!(" -h, --help          This help");
    println!(" -V, --version       Version information");
    println!(" --version-short     Version information");
    println!(" --quiet             Quiet mode");
    println!(" --rate n            Force decoding at sampling rate n Hz");
    println!(" --force-stereo      Force decoding to stereo");
    println!(" --gain n            Adjust output volume n dB (negative is quieter)");
    println!(" --no-dither         Do not dither 16-bit output");
    println!(" --float             Output 32-bit floating-point samples");
    println!(" --force-wav         Force including a wav header on output");
    println!(" --packet-loss n     Simulate n % random packet loss");
    println!(" --save-range file   Saves check values for every frame to a file");
}

enum DecOutput {
    WavSeekable(WavWriter<BufWriter<File>>),
    WavStreaming(WavWriter<BufWriter<Box<dyn Write>>>),
    Raw(RawWriter<BufWriter<Box<dyn Write>>>),
}

impl DecOutput {
    fn write_f32(&mut self, buf: &[f32]) -> Result<(), String> {
        match self {
            Self::WavSeekable(w) => w.write_f32(buf),
            Self::WavStreaming(w) => w.write_f32(buf),
            Self::Raw(w) => w.write_f32(buf),
        }
        .map_err(|e| format!("Error writing float output: {e}"))
    }

    fn write_i16(&mut self, buf: &[i16]) -> Result<(), String> {
        match self {
            Self::WavSeekable(w) => w.write_i16(buf),
            Self::WavStreaming(w) => w.write_i16(buf),
            Self::Raw(w) => w.write_i16(buf),
        }
        .map_err(|e| format!("Error writing 16-bit PCM output: {e}"))
    }

    fn finalize(self) -> Result<(), String> {
        match self {
            Self::WavSeekable(w) => {
                let mut inner = w
                    .finalize_seekable()
                    .map_err(|e| format!("Error finalizing WAV header: {e}"))?;
                inner
                    .flush()
                    .map_err(|e| format!("Error flushing WAV output: {e}"))?;
                Ok(())
            }
            Self::WavStreaming(w) => w
                .finalize()
                .map_err(|e| format!("Error finalizing streaming WAV output: {e}")),
            Self::Raw(w) => w
                .finalize()
                .map_err(|e| format!("Error finalizing raw PCM output: {e}")),
        }
    }
}

struct OutputPipeline {
    sink: DecOutput,
    channels: usize,
    out_rate: u32,
    is_float: bool,
    dither: Option<NoiseShapedDither>,
    resampler: Option<SincResampler>,
    post_clip_mem: Vec<f32>,
    resample_buf: Vec<f32>,
    i16_buf: Vec<i16>,
    link_in_48k: u64,
    link_out: u64,
    total_out_frames: u64,
}

impl OutputPipeline {
    fn new(
        sink: DecOutput,
        channels: usize,
        out_rate: u32,
        is_float: bool,
        use_dither: bool,
    ) -> Result<Self, String> {
        let dither = if !is_float && use_dither {
            Some(
                NoiseShapedDither::new(channels, out_rate)
                    .map_err(|e| format!("Failed initializing dither state: {e}"))?,
            )
        } else {
            None
        };
        let resampler = if out_rate != OPUS_RATE {
            let mut rs = SincResampler::new(channels, OPUS_RATE, out_rate, RESAMPLER_QUALITY)
                .map_err(|e| format!("Failed initializing resampler: {e}"))?;
            rs.skip_zeros();
            Some(rs)
        } else {
            None
        };

        Ok(Self {
            sink,
            channels,
            out_rate,
            is_float,
            dither,
            resampler,
            post_clip_mem: vec![0.0f32; channels],
            resample_buf: vec![0.0f32; RESAMPLE_OUT_FRAMES * channels],
            i16_buf: Vec::new(),
            link_in_48k: 0,
            link_out: 0,
            total_out_frames: 0,
        })
    }

    fn expected_link_out(&self) -> u64 {
        let r = u64::from(self.out_rate);
        let op = u64::from(OPUS_RATE);
        (self.link_in_48k / op) * r + ((self.link_in_48k % op) * r) / op
    }

    fn push_48k_frames(&mut self, pcm: &[f32], frames: usize) -> Result<(), String> {
        if frames == 0 {
            return Ok(());
        }
        let ch = self.channels;
        if self.resampler.is_none() {
            self.write_final_chunk(&pcm[..frames * ch], frames, false)?;
            self.link_in_48k = self.link_in_48k.saturating_add(frames as u64);
            self.link_out = self.link_out.saturating_add(frames as u64);
            self.total_out_frames = self.total_out_frames.saturating_add(frames as u64);
            return Ok(());
        }

        self.link_in_48k = self.link_in_48k.saturating_add(frames as u64);
        let max_total = self.expected_link_out();
        let mut consumed = 0usize;

        while consumed < frames {
            let (in_used, out_written) = {
                let rs = self
                    .resampler
                    .as_mut()
                    .ok_or_else(|| "missing resampler".to_string())?;
                rs.process_interleaved(&pcm[consumed * ch..frames * ch], &mut self.resample_buf)
                    .map_err(|e| format!("Resampler error: {e}"))?
            };
            consumed += in_used;

            if out_written > 0 {
                let allow = max_total.saturating_sub(self.link_out) as usize;
                let emit = out_written.min(allow);
                if emit > 0 {
                    let mut tmp = Vec::new();
                    std::mem::swap(&mut tmp, &mut self.resample_buf);
                    let res = self.write_final_chunk(&tmp[..emit * ch], emit, true);
                    std::mem::swap(&mut tmp, &mut self.resample_buf);
                    res?;
                    self.link_out = self.link_out.saturating_add(emit as u64);
                    self.total_out_frames = self.total_out_frames.saturating_add(emit as u64);
                }
            }

            if in_used == 0 && out_written == 0 {
                break;
            }
        }
        Ok(())
    }

    fn finish_link(&mut self, reset_for_next: bool) -> Result<(), String> {
        if self.resampler.is_some() {
            let max_total = self.expected_link_out();
            let ch = self.channels;
            loop {
                let out_written = {
                    let rs = self
                        .resampler
                        .as_mut()
                        .ok_or_else(|| "missing resampler".to_string())?;
                    rs.flush_interleaved(&mut self.resample_buf)
                        .map_err(|e| format!("Resampler flush error: {e}"))?
                };
                if out_written == 0 {
                    break;
                }
                let allow = max_total.saturating_sub(self.link_out) as usize;
                let emit = out_written.min(allow);
                if emit > 0 {
                    let mut tmp = Vec::new();
                    std::mem::swap(&mut tmp, &mut self.resample_buf);
                    let res = self.write_final_chunk(&tmp[..emit * ch], emit, true);
                    std::mem::swap(&mut tmp, &mut self.resample_buf);
                    res?;
                    self.link_out = self.link_out.saturating_add(emit as u64);
                    self.total_out_frames = self.total_out_frames.saturating_add(emit as u64);
                }
                if self.link_out >= max_total {
                    break;
                }
            }
            if reset_for_next {
                if let Some(rs) = self.resampler.as_mut() {
                    rs.reset();
                    rs.skip_zeros();
                }
            }
        }
        self.link_in_48k = 0;
        self.link_out = 0;
        Ok(())
    }

    fn write_final_chunk(
        &mut self,
        pcm: &[f32],
        frames: usize,
        apply_post_softclip: bool,
    ) -> Result<(), String> {
        let samples = frames * self.channels;
        if self.is_float {
            return self.sink.write_f32(&pcm[..samples]);
        }

        let mut clipped_storage: Vec<f32>;
        let src: &[f32] = if apply_post_softclip {
            clipped_storage = pcm[..samples].to_vec();
            opus_pcm_soft_clip(
                &mut clipped_storage,
                frames,
                self.channels,
                &mut self.post_clip_mem,
            );
            &clipped_storage
        } else {
            &pcm[..samples]
        };

        self.i16_buf.resize(samples, 0);
        if let Some(dither) = &mut self.dither {
            // Flush sub-(-120 dBFS) (< 1/30 of a 16-bit LSB) Opus DC-filter decay tails (~1.6e-7)
            // and CELT anti-denormal bias (~2e-34) to exact 0.0f32 so NoiseShapedDither's
            // 17-frame silence-muting state machine engages cleanly on digital silence without
            // affecting audible/sub-LSB signals (e.g. -72 dBFS = 2.5e-4, -96 dBFS = 1.6e-5).
            const DITHER_SILENCE_FLOOR: f32 = 1.0e-6;
            let flushed: Vec<f32>;
            let dither_in: &[f32] = if src.iter().any(|&x| x != 0.0 && x.abs() < DITHER_SILENCE_FLOOR)
            {
                flushed = src
                    .iter()
                    .map(|&x| if x.abs() < DITHER_SILENCE_FLOOR { 0.0 } else { x })
                    .collect();
                &flushed
            } else {
                src
            };
            dither
                .dither_to_i16(dither_in, &mut self.i16_buf[..samples])
                .map_err(|e| format!("Dither error: {e}"))?;
        } else {
            quantize_i16_no_dither(src, &mut self.i16_buf[..samples])
                .map_err(|e| format!("Quantization error: {e}"))?;
        }
        self.sink.write_i16(&self.i16_buf[..samples])
    }

    fn finalize(mut self) -> Result<u64, String> {
        self.finish_link(false)?;
        let total = self.total_out_frames;
        self.sink.finalize()?;
        Ok(total)
    }
}

fn print_link_metadata(
    head: &OpusHead,
    tags: &OpusTags,
    out_rate: u32,
    out_channels: usize,
    manual_gain_db: f64,
    first_link: bool,
) {
    if first_link {
        eprintln!(
            "Decoding to {} Hz ({} channel{})",
            out_rate,
            out_channels,
            if out_channels == 1 { "" } else { "s" }
        );
    } else {
        eprintln!("New logical stream:");
    }
    if let Some(enc_tag) = tags.get_first_comment("ENCODER") {
        eprintln!("Encoded with {enc_tag}");
    }
    if head.output_gain != 0 {
        eprintln!("Playback gain: {:.6} dB", head.output_gain_db());
    }
    if manual_gain_db != 0.0 {
        eprintln!("Manual gain: {manual_gain_db:.6} dB");
    }
    for (k, v) in &tags.comments {
        if k.eq_ignore_ascii_case("METADATA_BLOCK_PICTURE")
            || k.eq_ignore_ascii_case("ENCODER")
        {
            continue;
        }
        eprintln!("{k}={v}");
    }
}

#[derive(Debug, Clone)]
struct DecConfig {
    quiet: bool,
    explicit_rate: Option<u32>,
    force_stereo: bool,
    manual_gain_db: f64,
    no_dither: bool,
    is_float: bool,
    force_wav: bool,
    packet_loss_perc: f64,
    in_path: String,
    out_path: String,
}

/// Runs `opusdec` with the provided arguments (excluding `argv[0]`) and returns the process exit code.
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
    let items = match parse_args(args, OPUSDEC_OPTIONS) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("opusdec: {e}");
            print_usage();
            return Ok(1);
        }
    };

    let mut quiet = false;
    let mut explicit_rate: Option<u32> = None;
    let mut force_stereo = false;
    let mut manual_gain_db: f64 = 0.0;
    let mut no_dither = false;
    let mut is_float = false;
    let mut force_wav = false;
    let mut packet_loss_perc: f64 = 0.0;
    let mut range_file: Option<File> = None;
    let mut positionals: Vec<String> = Vec::new();

    for item in items {
        match item {
            ParsedItem::Positional(p) => positionals.push(p),
            ParsedItem::Option { long, value } => match long {
                "help" => {
                    print_usage();
                    return Ok(0);
                }
                "version" | "version-short" => {
                    print_version();
                    return Ok(0);
                }
                "quiet" => quiet = true,
                "rate" => {
                    let s = value.as_deref().unwrap_or("");
                    let r: i64 = s
                        .parse()
                        .map_err(|_| format!("Invalid sample rate: {s}"))?;
                    if r <= 0 || r > i64::from(u32::MAX) {
                        return Err(format!("Invalid sample rate: {s}"));
                    }
                    explicit_rate = Some(r as u32);
                }
                "force-stereo" => force_stereo = true,
                "gain" => {
                    let s = value.as_deref().unwrap_or("");
                    let g: f64 = s.parse().map_err(|_| format!("Invalid gain: {s}"))?;
                    if !g.is_finite() {
                        return Err(format!("Invalid gain: {s}"));
                    }
                    manual_gain_db = g;
                }
                "no-dither" => no_dither = true,
                "float" => {
                    is_float = true;
                    no_dither = true;
                }
                "force-wav" => force_wav = true,
                "packet-loss" => {
                    let s = value.as_deref().unwrap_or("");
                    let p: f64 = s
                        .parse()
                        .map_err(|_| format!("Invalid packet-loss percentage: {s}"))?;
                    if !p.is_finite() || !(0.0..=100.0).contains(&p) {
                        return Err(format!(
                            "Invalid packet-loss percentage: {s} (must be 0..=100)"
                        ));
                    }
                    packet_loss_perc = p;
                }
                "save-range" => {
                    let s = value.as_deref().unwrap_or("");
                    let f = File::create(s).map_err(|e| {
                        format!("Error opening range file '{s}' for writing: {e}")
                    })?;
                    range_file = Some(f);
                }
                _ => {}
            },
        }
    }

    if positionals.is_empty() || positionals.len() > 2 {
        print_usage();
        return Ok(1);
    }
    if positionals.len() == 1 {
        return Err("No soundcard support".to_string());
    }

    let cfg = DecConfig {
        quiet,
        explicit_rate,
        force_stereo,
        manual_gain_db,
        no_dither,
        is_float,
        force_wav,
        packet_loss_perc,
        in_path: positionals[0].clone(),
        out_path: positionals[1].clone(),
    };

    let loss_perc: u8 = if cfg.packet_loss_perc > 0.0 {
        cfg.packet_loss_perc.round().clamp(0.0, 100.0) as u8
    } else {
        0
    };

    if cfg.in_path == "-" {
        if let Some(rf) = range_file {
            let tee = RangeTeeReader::with_packet_loss(
                BufReader::new(io::stdin()),
                BufWriter::new(rf),
                loss_perc,
                DEFAULT_PLC_SEED,
            )?;
            let mut of = OggOpusFile::open_unseekable(tee)
                .map_err(|e| format!("Failed to open '-': {e}"))?;
            decode_stream(&mut of, &cfg)?;
            of.into_inner().finish_range()?;
        } else {
            let mut of = OggOpusFile::open_unseekable(BufReader::new(io::stdin()))
                .map_err(|e| format!("Failed to open '-': {e}"))?;
            decode_stream(&mut of, &cfg)?;
        }
        return Ok(0);
    }

    // Try file: URL first (matching opusfile/opusdec.c), then fall back to literal local path.
    let mut file = if let Some(url_path) = parse_file_url(&cfg.in_path) {
        match File::open(&url_path) {
            Ok(f) => f,
            Err(_) => File::open(&cfg.in_path)
                .map_err(|e| format!("Failed to open '{}': {e}", cfg.in_path))?,
        }
    } else {
        File::open(&cfg.in_path).map_err(|e| format!("Failed to open '{}': {e}", cfg.in_path))?
    };

    let is_seekable = file.stream_position().is_ok();
    if !is_seekable {
        if let Some(rf) = range_file {
            let tee = RangeTeeReader::with_packet_loss(
                BufReader::new(file),
                BufWriter::new(rf),
                loss_perc,
                DEFAULT_PLC_SEED,
            )?;
            let mut of = OggOpusFile::open_unseekable(tee)
                .map_err(|e| format!("Failed to open '{}': {e}", cfg.in_path))?;
            decode_stream(&mut of, &cfg)?;
            of.into_inner().finish_range()?;
        } else {
            let mut of = OggOpusFile::open_unseekable(BufReader::new(file))
                .map_err(|e| format!("Failed to open '{}': {e}", cfg.in_path))?;
            decode_stream(&mut of, &cfg)?;
        }
        return Ok(0);
    }

    let mut of = OggOpusFile::open_reader(BufReader::new(file))
        .map_err(|e| format!("Failed to open '{}': {e}", cfg.in_path))?;

    decode_stream(&mut of, &cfg)?;

    if let Some(rf) = range_file {
        let mut reader = of.into_inner();
        reader
            .seek(SeekFrom::Start(0))
            .map_err(|e| format!("Failed rewinding '{}' for --save-range: {e}", cfg.in_path))?;
        write_ranges_from_reader_with_loss(
            reader,
            BufWriter::new(rf),
            loss_perc,
            DEFAULT_PLC_SEED,
        )?;
    }

    Ok(0)
}

fn decode_stream<R: Read>(of: &mut OggOpusFile<R>, cfg: &DecConfig) -> Result<(), String> {
    let link0_head = of
        .head(Some(0))
        .map_err(|e| format!("Failed reading OpusHead: {e}"))?
        .clone();
    let link0_tags = of
        .tags(Some(0))
        .map_err(|e| format!("Failed reading OpusTags: {e}"))?
        .clone();

    let link0_eff_rate = if link0_head.input_sample_rate == 0 {
        OPUS_RATE
    } else {
        link0_head.input_sample_rate
    };
    let link0_ch = usize::from(link0_head.channels);

    let mut force_stereo = cfg.force_stereo;
    let mut force_rate = cfg.explicit_rate.is_some();
    let mut out_rate = cfg.explicit_rate.unwrap_or(link0_head.input_sample_rate);

    if of.seekable() && of.link_count() > 1 {
        let mut warned_rate = false;
        let mut warned_ch = false;
        for i in 1..of.link_count() {
            let h = of
                .head(Some(i))
                .map_err(|e| format!("Failed reading chained link {i} OpusHead: {e}"))?;
            let eff_r = if h.input_sample_rate == 0 {
                OPUS_RATE
            } else {
                h.input_sample_rate
            };
            if !force_rate && eff_r != link0_eff_rate {
                if !cfg.quiet && !warned_rate {
                    eprintln!(
                        "Warning: Chained stream with multiple input sample rates: forcing decode to 48 kHz."
                    );
                    warned_rate = true;
                }
                out_rate = OPUS_RATE;
                force_rate = true;
            }
            if !force_stereo && usize::from(h.channels) != link0_ch {
                if !cfg.quiet && !warned_ch {
                    eprintln!(
                        "Warning: Chained stream with multiple channel counts: forcing decode to stereo."
                    );
                    warned_ch = true;
                }
                force_stereo = true;
            }
        }
    }

    // Crazy input_sample_rate check (T2-F24-04):
    // 0 -> silently use 48000 (no "crazy" warning);
    // non-zero outside 8000..=192000 -> warn "Crazy input_rate" and force 48000.
    if out_rate == 0 {
        out_rate = OPUS_RATE;
    } else if !(8_000..=192_000).contains(&out_rate) {
        if !cfg.quiet {
            eprintln!("Warning: Crazy input_rate {out_rate}, decoding to 48000 instead.");
        }
        out_rate = OPUS_RATE;
    }

    let out_channels = if force_stereo { 2 } else { link0_ch };
    let out_mapping_family = if force_stereo {
        0
    } else {
        link0_head.mapping_family
    };

    // Configure gain (Header + R128_TRACK_GAIN + manual --gain), soft-clip, and packet loss.
    // GainType::Track and set_soft_clip(true) are intentionally retained in opusdec CLI to satisfy
    // RFC 7845 R128 track playback and float overshoot ceiling contracts (while ogg-opus::OggOpusFile
    // defaults to GainType::Header for libopusfile API parity).
    let manual_gain_q8 = (cfg.manual_gain_db * 256.0).round() as i32;
    of.set_gain_offset(GainType::Track, manual_gain_q8)
        .map_err(|e| format!("Failed setting decoder gain: {e}"))?;
    of.set_soft_clip(true);
    of.set_packet_loss_seed(DEFAULT_PLC_SEED);
    if cfg.packet_loss_perc > 0.0 {
        let perc = cfg.packet_loss_perc.round().clamp(0.0, 100.0) as u8;
        of.set_packet_loss_perc(perc);
    }

    // Open output sink (WAV seekable, WAV streaming stdout/FIFO, or raw PCM).
    let wav_format = cfg.force_wav
        || (cfg.out_path.len() >= 4
            && cfg.out_path.as_bytes()[cfg.out_path.len() - 4..].eq_ignore_ascii_case(b".wav"));

    let sink = if wav_format {
        let extensible = cfg.is_float
            || (!force_stereo
                && out_mapping_family == 1
                && (3..=8).contains(&out_channels));
        let wav_opts = WavWriterOptions {
            is_float: cfg.is_float,
            mapping_family: out_mapping_family,
            channel_mask: if cfg.is_float {
                match out_channels {
                    1 => Some(0x0004),
                    2 => Some(0x0003),
                    3..=8 if !force_stereo && out_mapping_family == 1 => None,
                    _ => Some(0),
                }
            } else {
                None
            },
            permute_from_vorbis: !force_stereo && out_mapping_family == 1,
            force_extensible: extensible,
        };
        let fmt = AudioFormat {
            sample_rate: out_rate,
            channels: out_channels,
            bits_per_sample: if cfg.is_float { 32 } else { 16 },
            total_samples: None,
        };
        if cfg.out_path == "-" {
            let out: Box<dyn Write> = Box::new(io::stdout());
            let w = WavWriter::with_options(BufWriter::new(out), fmt, wav_opts)
                .map_err(|e| format!("Failed creating WAV header on stdout: {e}"))?;
            DecOutput::WavStreaming(w)
        } else {
            let mut f = File::create(&cfg.out_path)
                .map_err(|e| format!("Failed creating output file '{}': {e}", cfg.out_path))?;
            if f.stream_position().is_ok() {
                let w = WavWriter::with_options(BufWriter::new(f), fmt, wav_opts)
                    .map_err(|e| format!("Failed creating WAV header: {e}"))?;
                DecOutput::WavSeekable(w)
            } else {
                if !cfg.quiet {
                    eprintln!(
                        "Warning: Cannot update audio size in output file; size will be incorrect."
                    );
                }
                let out: Box<dyn Write> = Box::new(f);
                let w = WavWriter::with_options(BufWriter::new(out), fmt, wav_opts)
                    .map_err(|e| format!("Failed creating streaming WAV header: {e}"))?;
                DecOutput::WavStreaming(w)
            }
        }
    } else {
        let out: Box<dyn Write> = if cfg.out_path == "-" {
            Box::new(io::stdout())
        } else {
            let f = File::create(&cfg.out_path)
                .map_err(|e| format!("Failed creating output file '{}': {e}", cfg.out_path))?;
            Box::new(f)
        };
        let w = RawWriter::new(BufWriter::new(out))
            .map_err(|e| format!("Failed creating raw output writer: {e}"))?;
        DecOutput::Raw(w)
    };

    if !cfg.quiet {
        print_link_metadata(
            &link0_head,
            &link0_tags,
            out_rate,
            out_channels,
            cfg.manual_gain_db,
            true,
        );
    }

    let mut pipeline = OutputPipeline::new(
        sink,
        out_channels,
        out_rate,
        cfg.is_float,
        !cfg.no_dither,
    )?;

    // Allocate scratch large enough for any channel count (up to 255) on chained transitions.
    let mut pcm_buf = vec![0.0f32; 5760 * out_channels.max(32)];
    let mut prev_link = of.current_link();
    let mut prev_holes = of.holes_seen();

    loop {
        let n = if force_stereo {
            of.read_float_stereo(&mut pcm_buf)
        } else {
            of.read_float(&mut pcm_buf)
        }
        .map_err(|e| format!("Decode error: {e}"))?;

        let cur_holes = of.holes_seen();
        if cur_holes > prev_holes {
            if !cfg.quiet {
                eprintln!("Warning: Hole detected in Ogg Opus stream; continuing decode.");
            }
            prev_holes = cur_holes;
        }

        if n == 0 {
            break;
        }

        let cur_link = of.current_link();
        if cur_link != prev_link {
            pipeline.finish_link(true)?;

            let new_head = of
                .head(None)
                .map_err(|e| format!("Failed reading chained OpusHead: {e}"))?
                .clone();
            let new_tags = of
                .tags(None)
                .map_err(|e| format!("Failed reading chained OpusTags: {e}"))?
                .clone();

            if !force_stereo && usize::from(new_head.channels) != out_channels {
                return Err(
                    "Error: channel count changed in a chained stream: aborting.".to_string(),
                );
            }

            if !force_rate {
                let new_eff_rate = if new_head.input_sample_rate == 0 {
                    OPUS_RATE
                } else {
                    new_head.input_sample_rate
                };
                if new_eff_rate != out_rate && !cfg.quiet {
                    eprintln!(
                        "Warning: input sampling rate changed in a chained stream: resampling remaining links to {out_rate}. Use --rate to override."
                    );
                }
            }

            if !cfg.quiet {
                print_link_metadata(
                    &new_head,
                    &new_tags,
                    out_rate,
                    out_channels,
                    cfg.manual_gain_db,
                    false,
                );
            }
            prev_link = cur_link;
        }

        pipeline.push_48k_frames(&pcm_buf, n)?;
    }

    let total_frames = pipeline.finalize()?;
    if !cfg.quiet {
        let dur_s = (total_frames as f64) / f64::from(out_rate);
        eprintln!("Decoding complete ({dur_s:.2}s, {total_frames} samples/ch)");
    }
    Ok(())
}
