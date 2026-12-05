#![forbid(unsafe_code)]

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use ogg_opus::OggOpusFile;
use opus_dsp_util::{AudioFormat, AudioInput, AudioOutput, WavReader, WavWriter, WavWriterOptions};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        let path = std::env::temp_dir().join(format!("opus_tools_it_{pid}_{id}_{label}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn opusenc_bin() -> &'static str {
    env!("CARGO_BIN_EXE_opusenc")
}

fn opusdec_bin() -> &'static str {
    env!("CARGO_BIN_EXE_opusdec")
}

fn gen_sine_interleaved(rate: u32, frames: usize, channels: usize, base_freq: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * channels);
    for i in 0..frames {
        let t = (i as f32) / (rate as f32);
        for c in 0..channels {
            let f = base_freq + (c as f32) * 150.0;
            out.push(0.4 * (2.0 * std::f32::consts::PI * f * t).sin());
        }
    }
    out
}

fn write_test_wav(path: &PathBuf, rate: u32, channels: usize, samples: &[f32]) {
    let f = File::create(path).expect("create wav");
    let fmt = AudioFormat {
        sample_rate: rate,
        channels,
        bits_per_sample: 16,
        total_samples: None,
    };
    let opts = WavWriterOptions {
        is_float: false,
        mapping_family: if channels > 2 { 1 } else { 0 },
        channel_mask: None,
        permute_from_vorbis: false,
        force_extensible: channels > 2,
    };
    let mut w = WavWriter::with_options(f, fmt, opts).expect("wav writer");
    let i16s: Vec<i16> = samples
        .iter()
        .map(|&s| (s * 32767.0).clamp(-32768.0, 32767.0).round() as i16)
        .collect();
    w.write_i16(&i16s).expect("write wav i16");
    w.finalize_seekable().expect("finalize wav");
}

fn minimal_png(width: u32, height: u32) -> Vec<u8> {
    // Minimal valid PNG with IHDR + IEND for parser/embedder validation.
    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }
    fn push_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(payload);
        let mut crc_input = Vec::with_capacity(4 + payload.len());
        crc_input.extend_from_slice(chunk_type);
        crc_input.extend_from_slice(payload);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    let mut png = Vec::new();
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(2); // RGB
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IEND", &[]);
    png
}

#[test]
fn help_version_and_quiet_flags() {
    for flag in ["-h", "--help", "--help-picture", "-V", "--version", "--version-short"] {
        let out = Command::new(opusenc_bin()).arg(flag).output().expect("run opusenc");
        assert_eq!(out.status.code(), Some(0), "opusenc {flag} failed");
        assert!(!out.stdout.is_empty(), "opusenc {flag} stdout empty");
    }
    for flag in ["-h", "--help", "-V", "--version", "--version-short"] {
        let out = Command::new(opusdec_bin()).arg(flag).output().expect("run opusdec");
        assert_eq!(out.status.code(), Some(0), "opusdec {flag} failed");
        assert!(!out.stdout.is_empty(), "opusdec {flag} stdout empty");
    }
}

#[test]
fn roundtrip_tags_privacy_filter_and_save_range_stereo_and_51() {
    let dir = TempDir::new("rt_range");

    // Stereo with tags, picture (pipe-in-filename!), serial, padding, and --save-range
    let wav_st = dir.path.join("st.wav");
    write_test_wav(&wav_st, 48000, 2, &gen_sine_interleaved(48000, 14400, 2, 440.0));
    let pipe_pic = dir.path.join("my|cover.png");
    fs::write(&pipe_pic, minimal_png(64, 64)).expect("write png");
    let icon32 = dir.path.join("icon32.png");
    fs::write(&icon32, minimal_png(32, 32)).expect("write icon");

    let opus_st = dir.path.join("st.opus");
    let enc_rng = dir.path.join("enc.rng");
    let dec_rng = dir.path.join("dec.rng");
    let dec_wav = dir.path.join("dec.wav");

    let enc_res = Command::new(opusenc_bin())
        .args([
            "--quiet",
            "--serial",
            "424242",
            "--bitrate",
            "96",
            "--music",
            "--title",
            "SecretTitle",
            "--comment",
            "CUSTOM=SecretVal",
            "--padding",
            "1024",
            "--picture",
            pipe_pic.to_str().expect("utf8"),
            "--picture",
            &format!("1||Icon||{}", icon32.to_str().expect("utf8")),
            "--save-range",
            enc_rng.to_str().expect("utf8"),
            wav_st.to_str().expect("utf8"),
            opus_st.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusenc");
    assert_eq!(enc_res.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&enc_res.stderr));
    assert!(enc_res.stderr.is_empty(), "--quiet must emit 0 bytes to stderr");

    // Verify metadata and ENCODER_OPTIONS privacy filter
    let of = OggOpusFile::open_reader(File::open(&opus_st).expect("open opus")).expect("parse opus");
    assert_eq!(of.serialno(Some(0)).expect("serial"), 424242);
    let tags = of.tags(Some(0)).expect("tags");
    assert_eq!(tags.get_first_comment("TITLE"), Some("SecretTitle"));
    assert_eq!(tags.get_first_comment("CUSTOM"), Some("SecretVal"));
    assert_eq!(tags.pictures().expect("pics").len(), 2);
    let enc_opts = tags.get_first_comment("ENCODER_OPTIONS").expect("ENCODER_OPTIONS");
    assert!(enc_opts.contains("--bitrate 96"));
    assert!(enc_opts.contains("--music"));
    for forbidden in ["SecretTitle", "SecretVal", "424242", "--serial", "--padding", "--quiet", "--save-range", "my|cover.png"] {
        assert!(!enc_opts.contains(forbidden), "ENCODER_OPTIONS leaked '{forbidden}': {enc_opts}");
    }

    // Decode with --save-range and verify bit-exact parity
    let dec_res = Command::new(opusdec_bin())
        .args([
            "--quiet",
            "--save-range",
            dec_rng.to_str().expect("utf8"),
            opus_st.to_str().expect("utf8"),
            dec_wav.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusdec");
    assert_eq!(dec_res.status.code(), Some(0), "stderr: {}", String::from_utf8_lossy(&dec_res.stderr));
    assert!(dec_res.stderr.is_empty(), "--quiet must emit 0 bytes to stderr");
    assert_eq!(
        fs::read_to_string(&enc_rng).expect("enc.rng"),
        fs::read_to_string(&dec_rng).expect("dec.rng"),
        "stereo --save-range must match bit-for-bit"
    );

    // Verify file:// URL decoding works
    let url_wav = dir.path.join("url.wav");
    let url_arg = format!("file://localhost{}", opus_st.to_str().expect("utf8"));
    let url_res = Command::new(opusdec_bin())
        .args(["--quiet", &url_arg, url_wav.to_str().expect("utf8")])
        .output()
        .expect("run opusdec url");
    assert_eq!(url_res.status.code(), Some(0));

    // Multistream 5.1 --save-range bit-exact parity + per-stream --set-ctl-int
    let wav_51 = dir.path.join("s51.wav");
    write_test_wav(&wav_51, 48000, 6, &gen_sine_interleaved(48000, 9600, 6, 300.0));
    let opus_51 = dir.path.join("s51.opus");
    let enc_51_rng = dir.path.join("enc51.rng");
    let dec_51_rng = dir.path.join("dec51.rng");
    let dec_51_wav = dir.path.join("dec51.wav");

    let enc_51 = Command::new(opusenc_bin())
        .args([
            "--quiet",
            "--bitrate",
            "256",
            "--set-ctl-int",
            "0:4010=5",
            "--set-ctl-int",
            "3:4002=16000",
            "--save-range",
            enc_51_rng.to_str().expect("utf8"),
            wav_51.to_str().expect("utf8"),
            opus_51.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusenc 5.1");
    assert_eq!(enc_51.status.code(), Some(0), "5.1 stderr: {}", String::from_utf8_lossy(&enc_51.stderr));

    let dec_51 = Command::new(opusdec_bin())
        .args([
            "--quiet",
            "--save-range",
            dec_51_rng.to_str().expect("utf8"),
            opus_51.to_str().expect("utf8"),
            dec_51_wav.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusdec 5.1");
    assert_eq!(dec_51.status.code(), Some(0), "5.1 dec stderr: {}", String::from_utf8_lossy(&dec_51.stderr));
    assert_eq!(
        fs::read_to_string(&enc_51_rng).expect("enc51.rng"),
        fs::read_to_string(&dec_51_rng).expect("dec51.rng"),
        "5.1 multistream --save-range must match bit-for-bit"
    );
}

#[test]
fn pipe_streaming_and_qext_ctl_4056() {
    let dir = TempDir::new("pipe_qext");

    // 96 kHz QEXT --set-ctl-int 4056=1
    let wav_96 = dir.path.join("in96.wav");
    write_test_wav(&wav_96, 96000, 2, &gen_sine_interleaved(96000, 9600, 2, 1000.0));
    let opus_96 = dir.path.join("out96.opus");
    let res_qext = Command::new(opusenc_bin())
        .args([
            "--quiet",
            "--bitrate",
            "384",
            "--set-ctl-int",
            "4056=1",
            wav_96.to_str().expect("utf8"),
            opus_96.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusenc qext");
    assert_eq!(res_qext.status.code(), Some(0), "qext stderr: {}", String::from_utf8_lossy(&res_qext.stderr));

    // Pipe WAV -> opusenc - - -> opusdec --force-wav - -
    let wav_48 = dir.path.join("in48.wav");
    write_test_wav(&wav_48, 48000, 2, &gen_sine_interleaved(48000, 9600, 2, 440.0));
    let wav_bytes = fs::read(&wav_48).expect("read wav");

    let mut enc_child = Command::new(opusenc_bin())
        .args(["--quiet", "--bitrate", "96", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn opusenc");
    enc_child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(&wav_bytes)
        .expect("write wav to stdin");
    let enc_out = enc_child.wait_with_output().expect("wait opusenc");
    assert_eq!(enc_out.status.code(), Some(0));
    assert!(enc_out.stdout.starts_with(b"OggS"));

    let mut dec_child = Command::new(opusdec_bin())
        .args(["--quiet", "--force-wav", "-", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn opusdec");
    dec_child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(&enc_out.stdout)
        .expect("write opus to stdin");
    let dec_out = dec_child.wait_with_output().expect("wait opusdec");
    assert_eq!(dec_out.status.code(), Some(0));
    assert!(dec_out.stdout.starts_with(b"RIFF\xff\xff\xff\xffWAVE"));

    let mut reader = WavReader::open(std::io::Cursor::new(&dec_out.stdout)).expect("parse streaming wav");
    let mut frames = 0usize;
    let mut buf = vec![0.0f32; 960 * 2];
    loop {
        let n = reader.read_f32(&mut buf).expect("read");
        if n == 0 {
            break;
        }
        frames += n;
    }
    assert_eq!(frames, 9600);
}

#[test]
fn rejects_invalid_ctl_and_picture_rules() {
    let dir = TempDir::new("neg_tests");
    let wav = dir.path.join("in.wav");
    write_test_wav(&wav, 48000, 2, &gen_sine_interleaved(48000, 4800, 2, 440.0));
    let out = dir.path.join("out.opus");
    let p16 = dir.path.join("p16.png");
    fs::write(&p16, minimal_png(16, 16)).expect("write 16x16");

    for bad_ctl in ["4002", "4031=0", "99999=1", "1:4010=5", "0:14006=777"] {
        let res = Command::new(opusenc_bin())
            .args([
                "--set-ctl-int",
                bad_ctl,
                wav.to_str().expect("utf8"),
                out.to_str().expect("utf8"),
            ])
            .output()
            .expect("run");
        assert_eq!(res.status.code(), Some(1), "expected failure for --set-ctl-int {bad_ctl}");
    }

    // Type 1 icon with 16x16 PNG must be rejected
    let res_icon = Command::new(opusenc_bin())
        .args([
            "--picture",
            &format!("1||BadIcon||{}", p16.to_str().expect("utf8")),
            wav.to_str().expect("utf8"),
            out.to_str().expect("utf8"),
        ])
        .output()
        .expect("run");
    assert_eq!(res_icon.status.code(), Some(1));

    // URL picture '-->' must be rejected
    let res_url = Command::new(opusenc_bin())
        .args([
            "--picture",
            "3|-->|URL||http://example.com/a.jpg",
            wav.to_str().expect("utf8"),
            out.to_str().expect("utf8"),
        ])
        .output()
        .expect("run");
    assert_eq!(res_url.status.code(), Some(1));

    // Oversized --padding (> 16 MiB) must be rejected quickly without OOM
    for bad_pad in ["16777217", "999999999"] {
        let start = std::time::Instant::now();
        let res_pad = Command::new(opusenc_bin())
            .args([
                "--padding",
                bad_pad,
                wav.to_str().expect("utf8"),
                out.to_str().expect("utf8"),
            ])
            .output()
            .expect("run");
        assert_eq!(
            res_pad.status.code(),
            Some(1),
            "expected exit 1 for --padding {bad_pad}"
        );
        assert!(
            start.elapsed() < std::time::Duration::from_secs(2),
            "--padding {bad_pad} took too long"
        );
    }
}

#[test]
fn multibyte_utf8_output_paths_do_not_panic() {
    let dir = TempDir::new("utf8_out");
    let wav = dir.path.join("in.wav");
    write_test_wav(&wav, 48000, 2, &gen_sine_interleaved(48000, 4800, 2, 440.0));
    let opus = dir.path.join("in.opus");

    let enc = Command::new(opusenc_bin())
        .args([
            "--quiet",
            wav.to_str().expect("utf8"),
            opus.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusenc");
    assert_eq!(enc.status.code(), Some(0));

    // Both filenames place (len - 4) inside a multi-byte UTF-8 code point.
    for name in ["テスト", "🎵a"] {
        let out_pcm = dir.path.join(name);
        let dec = Command::new(opusdec_bin())
            .args([
                "--quiet",
                opus.to_str().expect("utf8"),
                out_pcm.to_str().expect("utf8"),
            ])
            .output()
            .expect("run opusdec");
        assert_eq!(
            dec.status.code(),
            Some(0),
            "opusdec panicked/failed on UTF-8 output '{name}': {}",
            String::from_utf8_lossy(&dec.stderr)
        );
        assert!(dec.stderr.is_empty());
        let raw_len = fs::metadata(&out_pcm).expect("stat raw pcm").len();
        assert_eq!(raw_len, 4800 * 2 * 2, "unexpected raw PCM size for '{name}'");
    }
}

#[cfg(unix)]
#[test]
fn non_utf8_os_cli_args_exit_1_without_panic() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let bad_comment = OsString::from_vec(b"KEY=\xff\xfe".to_vec());
    let enc = Command::new(opusenc_bin())
        .arg("--comment")
        .arg(&bad_comment)
        .arg("in.wav")
        .arg("out.opus")
        .output()
        .expect("run opusenc non-utf8");
    assert_eq!(
        enc.status.code(),
        Some(1),
        "opusenc must exit 1 (not panic 101) on non-UTF-8 arg, stderr: {}",
        String::from_utf8_lossy(&enc.stderr)
    );
    assert!(!enc.stderr.is_empty());

    let bad_out = OsString::from_vec(b"/tmp/\xff_bad.pcm".to_vec());
    let dec = Command::new(opusdec_bin())
        .arg("--quiet")
        .arg("in.opus")
        .arg(&bad_out)
        .output()
        .expect("run opusdec non-utf8");
    assert_eq!(
        dec.status.code(),
        Some(1),
        "opusdec must exit 1 (not panic 101) on non-UTF-8 arg, stderr: {}",
        String::from_utf8_lossy(&dec.stderr)
    );
    assert!(!dec.stderr.is_empty());
}

#[test]
fn packet_loss_save_range_records_plc_frames_and_matches_stdin() {
    let dir = TempDir::new("plc_range");
    let wav = dir.path.join("in.wav");
    write_test_wav(&wav, 48000, 2, &gen_sine_interleaved(48000, 24000, 2, 440.0));
    let opus = dir.path.join("in.opus");
    let clean_rng = dir.path.join("clean.rng");
    let plc_rng = dir.path.join("plc.rng");
    let plc_stdin_rng = dir.path.join("plc_stdin.rng");
    let clean_wav = dir.path.join("clean.wav");
    let plc_wav = dir.path.join("plc.wav");
    let plc_stdin_wav = dir.path.join("plc_stdin.wav");

    let enc = Command::new(opusenc_bin())
        .args([
            "--quiet",
            "--bitrate",
            "96",
            wav.to_str().expect("utf8"),
            opus.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusenc");
    assert_eq!(enc.status.code(), Some(0));

    let dec_clean = Command::new(opusdec_bin())
        .args([
            "--quiet",
            "--save-range",
            clean_rng.to_str().expect("utf8"),
            opus.to_str().expect("utf8"),
            clean_wav.to_str().expect("utf8"),
        ])
        .output()
        .expect("run clean opusdec");
    assert_eq!(dec_clean.status.code(), Some(0));

    let dec_plc = Command::new(opusdec_bin())
        .args([
            "--quiet",
            "--packet-loss",
            "50",
            "--save-range",
            plc_rng.to_str().expect("utf8"),
            opus.to_str().expect("utf8"),
            plc_wav.to_str().expect("utf8"),
        ])
        .output()
        .expect("run plc opusdec");
    assert_eq!(dec_plc.status.code(), Some(0));

    // Also test unseekable stdin with --packet-loss 50 --save-range
    let opus_bytes = fs::read(&opus).expect("read opus");
    let mut stdin_child = Command::new(opusdec_bin())
        .args([
            "--quiet",
            "--packet-loss",
            "50",
            "--save-range",
            plc_stdin_rng.to_str().expect("utf8"),
            "-",
            plc_stdin_wav.to_str().expect("utf8"),
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn stdin plc opusdec");
    stdin_child
        .stdin
        .as_mut()
        .expect("stdin")
        .write_all(&opus_bytes)
        .expect("write opus");
    let stdin_out = stdin_child.wait_with_output().expect("wait stdin plc");
    assert_eq!(stdin_out.status.code(), Some(0));

    let clean_text = fs::read_to_string(&clean_rng).expect("read clean.rng");
    let plc_text = fs::read_to_string(&plc_rng).expect("read plc.rng");
    let plc_stdin_text = fs::read_to_string(&plc_stdin_rng).expect("read plc_stdin.rng");

    let clean_lines: Vec<&str> = clean_text.lines().collect();
    let plc_lines: Vec<&str> = plc_text.lines().collect();
    assert!(!clean_lines.is_empty());
    assert_eq!(clean_lines.len(), plc_lines.len(), "line count must match");
    assert_ne!(
        clean_text, plc_text,
        "--packet-loss 50 --save-range must differ from lossless --save-range"
    );
    assert!(
        plc_lines.iter().any(|l| l.ends_with(", 0]")),
        "PLC range output must contain ', 0]' entries for lost frames:\n{plc_text}"
    );
    assert_eq!(
        plc_text, plc_stdin_text,
        "seekable and unseekable stdin --packet-loss 50 --save-range must match bit-for-bit"
    );
}

#[test]
fn float_wav_channel_mask_matches_c_opusdec() {
    let dir = TempDir::new("float_mask");

    fn parse_fmt_extensible_mask(wav_bytes: &[u8]) -> (u32, u16, u32) {
        assert!(wav_bytes.len() >= 12 && &wav_bytes[0..4] == b"RIFF" && &wav_bytes[8..12] == b"WAVE");
        let mut off = 12usize;
        while off + 8 <= wav_bytes.len() {
            let id = &wav_bytes[off..off + 4];
            let sz = u32::from_le_bytes([
                wav_bytes[off + 4],
                wav_bytes[off + 5],
                wav_bytes[off + 6],
                wav_bytes[off + 7],
            ]) as usize;
            let body = &wav_bytes[off + 8..off + 8 + sz];
            if id == b"fmt " {
                assert!(body.len() >= 40, "expected 40-byte WAVEFORMATEXTENSIBLE fmt chunk");
                let tag = u16::from_le_bytes([body[0], body[1]]);
                let mask = u32::from_le_bytes([body[20], body[21], body[22], body[23]]);
                return (sz as u32, tag, mask);
            }
            off += 8 + sz + (sz & 1);
        }
        panic!("fmt chunk not found in WAV");
    }

    let cases: &[(&str, usize, &[&str], u32)] = &[
        ("mono", 1, &[], 0x0004),
        ("stereo", 2, &[], 0x0003),
        ("s51", 6, &[], 0x003F),
        ("ambix4", 4, &["--channels", "ambix"], 0x0000),
    ];

    for &(label, ch, extra_enc_args, expected_mask) in cases {
        let in_wav = dir.path.join(format!("{label}_in.wav"));
        let opus = dir.path.join(format!("{label}.opus"));
        let out_wav = dir.path.join(format!("{label}_out.wav"));
        write_test_wav(&in_wav, 48000, ch, &gen_sine_interleaved(48000, 4800, ch, 440.0));

        let mut enc_cmd = Command::new(opusenc_bin());
        enc_cmd.arg("--quiet");
        enc_cmd.args(extra_enc_args);
        enc_cmd.arg(in_wav.to_str().expect("utf8"));
        enc_cmd.arg(opus.to_str().expect("utf8"));
        let enc = enc_cmd.output().expect("run opusenc");
        assert_eq!(
            enc.status.code(),
            Some(0),
            "enc {label} stderr: {}",
            String::from_utf8_lossy(&enc.stderr)
        );

        let dec = Command::new(opusdec_bin())
            .args([
                "--quiet",
                "--float",
                opus.to_str().expect("utf8"),
                out_wav.to_str().expect("utf8"),
            ])
            .output()
            .expect("run opusdec --float");
        assert_eq!(
            dec.status.code(),
            Some(0),
            "dec {label} stderr: {}",
            String::from_utf8_lossy(&dec.stderr)
        );

        let bytes = fs::read(&out_wav).expect("read out wav");
        let (fmt_sz, tag, mask) = parse_fmt_extensible_mask(&bytes);
        assert_eq!(fmt_sz, 40, "{label}: expected 40-byte fmt chunk");
        assert_eq!(tag, 0xFFFE, "{label}: expected WAVE_FORMAT_EXTENSIBLE");
        assert_eq!(
            mask, expected_mask,
            "{label}: expected dwChannelMask {expected_mask:#06x}, got {mask:#06x}"
        );
    }
}

#[cfg(unix)]
#[test]
fn fifo_non_seekable_input_save_range_and_fifo_wav_output() {
    use std::io::Read;
    use std::thread;

    let dir = TempDir::new("fifo_io");
    let wav = dir.path.join("in.wav");
    write_test_wav(&wav, 48000, 2, &gen_sine_interleaved(48000, 9600, 2, 440.0));
    let opus = dir.path.join("in.opus");
    let enc_rng = dir.path.join("enc.rng");

    let enc = Command::new(opusenc_bin())
        .args([
            "--quiet",
            "--save-range",
            enc_rng.to_str().expect("utf8"),
            wav.to_str().expect("utf8"),
            opus.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusenc");
    assert_eq!(enc.status.code(), Some(0));
    let opus_bytes = fs::read(&opus).expect("read opus");

    // 1. Non-seekable FIFO input with --save-range must emit full bit-exact range output
    let in_fifo = dir.path.join("in.fifo");
    let mk_in = Command::new("mkfifo")
        .arg(&in_fifo)
        .status()
        .expect("mkfifo in");
    assert!(mk_in.success(), "mkfifo in.fifo failed");

    let fifo_rng = dir.path.join("fifo.rng");
    let fifo_dec_wav = dir.path.join("fifo_dec.wav");
    let in_fifo_writer = in_fifo.clone();
    let opus_bytes_writer = opus_bytes.clone();
    let writer_handle = thread::spawn(move || {
        let mut f = File::create(&in_fifo_writer).expect("open in.fifo for write");
        f.write_all(&opus_bytes_writer).expect("write opus to in.fifo");
    });

    let dec_in_fifo = Command::new(opusdec_bin())
        .args([
            "--quiet",
            "--save-range",
            fifo_rng.to_str().expect("utf8"),
            in_fifo.to_str().expect("utf8"),
            fifo_dec_wav.to_str().expect("utf8"),
        ])
        .output()
        .expect("run opusdec on in.fifo");
    writer_handle.join().expect("join writer thread");
    assert_eq!(
        dec_in_fifo.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&dec_in_fifo.stderr)
    );
    assert_eq!(
        fs::read_to_string(&fifo_rng).expect("read fifo.rng"),
        fs::read_to_string(&enc_rng).expect("read enc.rng"),
        "FIFO input --save-range must match opusenc --save-range bit-for-bit"
    );

    // 2. Non-seekable FIFO WAV output must succeed with exit 0 and streaming 0xFFFFFFFF header
    let out_fifo = dir.path.join("out.wav");
    let mk_out = Command::new("mkfifo")
        .arg(&out_fifo)
        .status()
        .expect("mkfifo out");
    assert!(mk_out.success(), "mkfifo out.wav failed");

    let out_fifo_reader = out_fifo.clone();
    let reader_handle = thread::spawn(move || {
        let mut f = File::open(&out_fifo_reader).expect("open out.wav fifo for read");
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).expect("read out.wav fifo");
        buf
    });

    let dec_out_fifo = Command::new(opusdec_bin())
        .args([opus.to_str().expect("utf8"), out_fifo.to_str().expect("utf8")])
        .output()
        .expect("run opusdec to out.wav fifo");
    let streamed_wav = reader_handle.join().expect("join reader thread");
    assert_eq!(
        dec_out_fifo.status.code(),
        Some(0),
        "opusdec to FIFO WAV failed: {}",
        String::from_utf8_lossy(&dec_out_fifo.stderr)
    );
    let stderr_str = String::from_utf8_lossy(&dec_out_fifo.stderr);
    assert!(
        stderr_str.contains("Cannot update audio size in output file"),
        "expected non-seekable WAV warning on stderr, got: {stderr_str}"
    );
    assert!(
        streamed_wav.starts_with(b"RIFF\xff\xff\xff\xffWAVE"),
        "expected streaming 0xFFFFFFFF WAV header on FIFO output"
    );

    let mut wav_reader =
        WavReader::open(std::io::Cursor::new(&streamed_wav)).expect("parse FIFO streaming WAV");
    let mut frames = 0usize;
    let mut pcm = vec![0.0f32; 960 * 2];
    loop {
        let n = wav_reader.read_f32(&mut pcm).expect("read wav");
        if n == 0 {
            break;
        }
        frames += n;
    }
    assert_eq!(frames, 9600);
}
