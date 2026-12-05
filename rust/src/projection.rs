//! Ambisonics projection helpers, layout selection, and the projection
//! encoder/decoder front-ends.
//!
//! Mirrors `opus_projection_{encoder,decoder}.c` for mapping family 3 by
//! selecting the appropriate precomputed mixing/demixing matrices and wiring
//! them through the multistream encoder/decoder glue.

use alloc::vec;
use alloc::vec::Vec;

use crate::celt::isqrt32;
use crate::mapping_matrix::{
    MappingMatrix, MappingMatrixView, mapping_matrix_get_ambisonic, mapping_matrix_get_size,
    mapping_matrix_init, mapping_matrix_init_transposed,
    mapping_matrix_multiply_channel_out_float, mapping_matrix_multiply_channel_out_int24,
    mapping_matrix_multiply_channel_out_short,
};
#[cfg(not(all(feature = "fixed_point", feature = "enable_res24")))]
use crate::mapping_matrix::{
    mapping_matrix_multiply_channel_in_float, mapping_matrix_multiply_channel_in_int24,
    mapping_matrix_multiply_channel_in_short,
};
use crate::opus_multistream::{
    MultistreamAnalysisInput, OpusMultistreamDecoder, OpusMultistreamDecoderCtlRequest,
    OpusMultistreamDecoderError, OpusMultistreamEncoder, OpusMultistreamEncoderCtlRequest,
    OpusMultistreamEncoderError, opus_multistream_decode_native_with_handler,
    opus_multistream_decoder_create, opus_multistream_decoder_ctl,
    opus_multistream_decoder_get_size, opus_multistream_encoder_create,
    opus_multistream_encoder_ctl, opus_multistream_encoder_get_size,
};

#[cfg(not(all(feature = "fixed_point", feature = "enable_res24")))]
use crate::opus_multistream::opus_multistream_encode_float_with_analysis as encode_projection_pcm;
#[cfg(all(feature = "fixed_point", feature = "enable_res24"))]
use crate::opus_multistream::opus_multistream_encode24_with_analysis as encode_projection_pcm;

/// Errors surfaced by the projection helper routines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionError {
    /// Inputs fall outside the valid ambisonics ranges.
    BadArgument,
    /// The requested mapping family or ambisonics order is unsupported.
    Unimplemented,
    /// Intermediate size calculations overflowed `usize`.
    SizeOverflow,
}

/// Derived projection layout for an ambisonics configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProjectionLayout {
    pub channels: usize,
    pub streams: usize,
    pub coupled_streams: usize,
    pub order_plus_one: usize,
    pub mixing: MappingMatrixView<'static>,
    pub mixing_matrix_size_bytes: usize,
    pub demixing_matrix_size_bytes: usize,
}

impl ProjectionLayout {
    /// Returns the size in bytes of the demixing submatrix that is exposed via
    /// the projection CTLs (channels x input streams, 16-bit little-endian).
    pub fn demixing_subset_size_bytes(&self) -> Result<usize, ProjectionError> {
        let nb_input_streams = self
            .streams
            .checked_add(self.coupled_streams)
            .ok_or(ProjectionError::SizeOverflow)?;
        self.channels
            .checked_mul(nb_input_streams)
            .and_then(|cells| cells.checked_mul(core::mem::size_of::<i16>()))
            .ok_or(ProjectionError::SizeOverflow)
    }

    /// Returns a single cell `(row, col)` of the demixing matrix, which is the
    /// exact transpose of the orthogonal mixing matrix (`mixing.cell(col, row)`).
    #[inline]
    pub fn demixing_cell(&self, row: usize, col: usize) -> i16 {
        self.mixing.cell(col, row)
    }

    /// Builds an owned transposed demixing matrix matching C
    /// `mapping_matrix_init_transposed`.
    pub fn demixing_matrix(&self) -> MappingMatrix {
        assert_eq!(self.mixing.gain_db, 0);
        mapping_matrix_init_transposed(
            self.mixing.cols,
            self.mixing.rows,
            self.mixing.gain_db,
            self.mixing.data,
            self.mixing.data.len() * core::mem::size_of::<i16>(),
        )
    }

    /// Returns the demixing matrix gain in 7.8 fixed-point dB.
    #[inline]
    pub fn demixing_gain_db(&self) -> i32 {
        self.mixing.gain_db
    }
}

/// Selects the ambisonics layout and precomputed matrices for mapping family 3.
///
/// Mirrors the layout validation in `opus_projection_ambisonics_encoder_init`.
pub fn projection_layout(
    channels: usize,
    mapping_family: u8,
) -> Result<ProjectionLayout, ProjectionError> {
    const PROJECTION_FAMILY: u8 = 3;
    if mapping_family != PROJECTION_FAMILY {
        return Err(ProjectionError::BadArgument);
    }

    let order_plus_one =
        get_order_plus_one_from_channels(channels).ok_or(ProjectionError::BadArgument)?;
    let (streams, coupled_streams) = get_streams_from_channels(channels);
    let mixing =
        mapping_matrix_get_ambisonic(order_plus_one - 1).ok_or(ProjectionError::Unimplemented)?;
    assert_eq!(mixing.gain_db, 0);

    // Ensure the selected matrix (and its transpose) can cover the requested layout.
    if streams + coupled_streams > mixing.rows || channels > mixing.cols {
        return Err(ProjectionError::BadArgument);
    }

    let mixing_matrix_size_bytes =
        mapping_matrix_get_size(mixing.rows, mixing.cols).ok_or(ProjectionError::BadArgument)?;
    let demixing_matrix_size_bytes =
        mapping_matrix_get_size(mixing.cols, mixing.rows).ok_or(ProjectionError::BadArgument)?;

    Ok(ProjectionLayout {
        channels,
        streams,
        coupled_streams,
        order_plus_one,
        mixing,
        mixing_matrix_size_bytes,
        demixing_matrix_size_bytes,
    })
}

/// Writes the exposed portion of the demixing matrix into `output` in the same
/// layout expected by the projection encoder CTL.
pub fn write_demixing_matrix_subset(
    layout: &ProjectionLayout,
    output: &mut [u8],
) -> Result<(), ProjectionError> {
    let nb_input_streams = layout
        .streams
        .checked_add(layout.coupled_streams)
        .ok_or(ProjectionError::SizeOverflow)?;
    let expected_size = layout.demixing_subset_size_bytes()?;
    if output.len() != expected_size {
        return Err(ProjectionError::BadArgument);
    }

    let mut offset = 0;
    for input_stream in 0..nb_input_streams {
        for channel in 0..layout.channels {
            let value = layout.demixing_cell(channel, input_stream).to_le_bytes();
            output[offset] = value[0];
            output[offset + 1] = value[1];
            offset += 2;
        }
    }

    Ok(())
}

/// Returns the exposed demixing submatrix size in bytes.
pub fn demixing_matrix_size(layout: &ProjectionLayout) -> Result<usize, ProjectionError> {
    layout.demixing_subset_size_bytes()
}

/// Returns the demixing matrix gain in 7.8 fixed-point dB.
pub fn demixing_matrix_gain(layout: &ProjectionLayout) -> i32 {
    layout.demixing_gain_db()
}

#[repr(C)]
struct OpusProjectionEncoderLayout {
    mixing_matrix_size_in_bytes: i32,
    demixing_matrix_size_in_bytes: i32,
}

#[repr(C)]
struct OpusProjectionDecoderLayout {
    demixing_matrix_size_in_bytes: i32,
}

#[inline]
fn align(value: usize) -> usize {
    #[repr(C)]
    struct AlignProbe {
        _tag: u8,
        _union: AlignUnion,
    }

    #[repr(C)]
    union AlignUnion {
        _ptr: *const (),
        _i32: i32,
        _f32: f32,
    }

    let alignment = core::mem::align_of::<AlignProbe>();
    value.div_ceil(alignment) * alignment
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpusProjectionEncoderError {
    BadArgument,
    Unimplemented,
    SizeOverflow,
    Multistream(OpusMultistreamEncoderError),
}

impl From<ProjectionError> for OpusProjectionEncoderError {
    #[inline]
    fn from(value: ProjectionError) -> Self {
        match value {
            ProjectionError::BadArgument => Self::BadArgument,
            ProjectionError::Unimplemented => Self::Unimplemented,
            ProjectionError::SizeOverflow => Self::SizeOverflow,
        }
    }
}

impl From<OpusMultistreamEncoderError> for OpusProjectionEncoderError {
    #[inline]
    fn from(value: OpusMultistreamEncoderError) -> Self {
        Self::Multistream(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpusProjectionDecoderError {
    BadArgument,
    Multistream(OpusMultistreamDecoderError),
}

impl From<OpusMultistreamDecoderError> for OpusProjectionDecoderError {
    #[inline]
    fn from(value: OpusMultistreamDecoderError) -> Self {
        Self::Multistream(value)
    }
}

/// Projection encoder state mirroring `OpusProjectionEncoder` from the
/// reference implementation.
#[derive(Debug)]
pub struct OpusProjectionEncoder<'mode> {
    layout: ProjectionLayout,
    ms_encoder: OpusMultistreamEncoder<'mode>,
}

impl<'mode> OpusProjectionEncoder<'mode> {
    #[inline]
    pub fn projection_layout(&self) -> &ProjectionLayout {
        &self.layout
    }

    #[inline]
    pub fn multistream_encoder(&mut self) -> &mut OpusMultistreamEncoder<'mode> {
        &mut self.ms_encoder
    }
}

/// Returns the number of bytes required to allocate a projection encoder.
#[must_use]
pub fn opus_projection_ambisonics_encoder_get_size(
    channels: usize,
    mapping_family: u8,
) -> Option<usize> {
    let layout = projection_layout(channels, mapping_family).ok()?;
    let ms_size = opus_multistream_encoder_get_size(layout.streams, layout.coupled_streams)?;
    align(core::mem::size_of::<OpusProjectionEncoderLayout>())
        .checked_add(layout.mixing_matrix_size_bytes)?
        .checked_add(layout.demixing_matrix_size_bytes)?
        .checked_add(ms_size)
}

/// Allocates and initialises a projection encoder state.
pub fn opus_projection_ambisonics_encoder_create(
    sample_rate: i32,
    channels: usize,
    mapping_family: u8,
    application: i32,
) -> Result<(OpusProjectionEncoder<'static>, usize, usize), OpusProjectionEncoderError> {
    let layout = projection_layout(channels, mapping_family)?;
    let mapping: Vec<u8> = (0..channels).map(|v| v as u8).collect();
    let ms_encoder = opus_multistream_encoder_create(
        sample_rate,
        channels,
        layout.streams,
        layout.coupled_streams,
        &mapping,
        application,
    )?;

    Ok((
        OpusProjectionEncoder { layout, ms_encoder },
        layout.streams,
        layout.coupled_streams,
    ))
}

/// Resets a projection encoder instance with a new ambisonics configuration.
pub fn opus_projection_ambisonics_encoder_init(
    encoder: &mut OpusProjectionEncoder<'_>,
    sample_rate: i32,
    channels: usize,
    mapping_family: u8,
    application: i32,
) -> Result<(usize, usize), OpusProjectionEncoderError> {
    let layout = projection_layout(channels, mapping_family)?;
    let mapping: Vec<u8> = (0..channels).map(|v| v as u8).collect();
    encoder.ms_encoder.init(
        sample_rate,
        channels,
        layout.streams,
        layout.coupled_streams,
        &mapping,
        application,
    )?;
    encoder.layout = layout;
    Ok((layout.streams, layout.coupled_streams))
}

pub enum OpusProjectionEncoderCtlRequest<'req> {
    GetDemixingMatrixSize(&'req mut usize),
    GetDemixingMatrixGain(&'req mut i32),
    GetDemixingMatrix(&'req mut [u8]),
    Multistream(OpusMultistreamEncoderCtlRequest<'req>),
}

pub fn opus_projection_encoder_ctl<'req>(
    encoder: &mut OpusProjectionEncoder<'_>,
    request: OpusProjectionEncoderCtlRequest<'req>,
) -> Result<(), OpusProjectionEncoderError> {
    match request {
        OpusProjectionEncoderCtlRequest::GetDemixingMatrixSize(out) => {
            *out = encoder
                .layout
                .demixing_subset_size_bytes()
                .map_err(OpusProjectionEncoderError::from)?;
        }
        OpusProjectionEncoderCtlRequest::GetDemixingMatrixGain(out) => {
            *out = encoder.layout.demixing_gain_db();
        }
        OpusProjectionEncoderCtlRequest::GetDemixingMatrix(out) => {
            write_demixing_matrix_subset(&encoder.layout, out)
                .map_err(OpusProjectionEncoderError::from)?;
        }
        OpusProjectionEncoderCtlRequest::Multistream(req) => {
            opus_multistream_encoder_ctl(&mut encoder.ms_encoder, req)?;
        }
    }
    Ok(())
}

#[cfg(not(all(feature = "fixed_point", feature = "enable_res24")))]
fn mix_i16(
    mixing_matrix: MappingMatrixView<'static>,
    channels: usize,
    pcm: &[i16],
    frame_size: usize,
) -> Vec<f32> {
    let mut mixed_res = vec![0.0f32; channels * frame_size];
    for row in 0..channels {
        mapping_matrix_multiply_channel_in_short(
            mixing_matrix,
            pcm,
            channels,
            &mut mixed_res[row..],
            row,
            channels,
            frame_size,
        );
    }

    mixed_res
}

#[cfg(not(all(feature = "fixed_point", feature = "enable_res24")))]
fn mix_float(
    mixing_matrix: MappingMatrixView<'static>,
    channels: usize,
    pcm: &[f32],
    frame_size: usize,
) -> Vec<f32> {
    let mut mixed_res = vec![0.0f32; channels * frame_size];
    for row in 0..channels {
        mapping_matrix_multiply_channel_in_float(
            mixing_matrix,
            pcm,
            channels,
            &mut mixed_res[row..],
            row,
            channels,
            frame_size,
        );
    }

    mixed_res
}

#[cfg(not(all(feature = "fixed_point", feature = "enable_res24")))]
fn mix_int24(
    mixing_matrix: MappingMatrixView<'static>,
    channels: usize,
    pcm: &[i32],
    frame_size: usize,
) -> Vec<f32> {
    let mut mixed_res = vec![0.0f32; channels * frame_size];
    for row in 0..channels {
        mapping_matrix_multiply_channel_in_int24(
            mixing_matrix,
            pcm,
            channels,
            &mut mixed_res[row..],
            row,
            channels,
            frame_size,
        );
    }

    mixed_res
}

// Keep native RES24 samples through matrix mixing. A float cannot represent
// every integer when projection produces values with more than 24 significant bits.
#[cfg(all(feature = "fixed_point", feature = "enable_res24"))]
fn mix_i16(
    matrix: MappingMatrixView<'static>,
    channels: usize,
    pcm: &[i16],
    frame_size: usize,
) -> Vec<i32> {
    let mut mixed = vec![0; channels * frame_size];
    for frame in 0..frame_size {
        for row in 0..channels {
            let mut sum = 0i32;
            for col in 0..channels {
                sum = sum.wrapping_add(
                    (i32::from(matrix.cell(row, col)) * i32::from(pcm[frame * channels + col]))
                        >> 8,
                );
            }
            mixed[frame * channels + row] = sum.wrapping_shl(1);
        }
    }
    mixed
}

#[cfg(all(feature = "fixed_point", feature = "enable_res24"))]
fn mix_float(
    matrix: MappingMatrixView<'static>,
    channels: usize,
    pcm: &[f32],
    frame_size: usize,
) -> Vec<i32> {
    let mut mixed = vec![0; channels * frame_size];
    for frame in 0..frame_size {
        for row in 0..channels {
            let mut sum = 0.0f32;
            for col in 0..channels {
                sum += f32::from(matrix.cell(row, col)) * pcm[frame * channels + col];
            }
            mixed[frame * channels + row] =
                crate::celt::float2int((sum * 256.0).clamp(-16777216.0, 16777216.0));
        }
    }
    mixed
}

#[cfg(all(feature = "fixed_point", feature = "enable_res24"))]
fn mix_int24(
    matrix: MappingMatrixView<'static>,
    channels: usize,
    pcm: &[i32],
    frame_size: usize,
) -> Vec<i32> {
    let mut mixed = vec![0; channels * frame_size];
    for frame in 0..frame_size {
        for row in 0..channels {
            let mut sum = 0i64;
            for col in 0..channels {
                sum += i64::from(matrix.cell(row, col)) * i64::from(pcm[frame * channels + col]);
            }
            let shifted =
                ((sum + 16384) >> 15).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32;
            mixed[frame * channels + row] = crate::celt::int24tores(shifted);
        }
    }
    mixed
}

pub fn opus_projection_encode(
    encoder: &mut OpusProjectionEncoder<'_>,
    pcm: &[i16],
    frame_size: usize,
    data: &mut [u8],
) -> Result<usize, OpusProjectionEncoderError> {
    let channels = encoder.layout.channels;
    let required = channels
        .checked_mul(frame_size)
        .ok_or(OpusProjectionEncoderError::BadArgument)?;
    if frame_size == 0 || pcm.len() < required {
        return Err(OpusProjectionEncoderError::BadArgument);
    }

    let mixed = mix_i16(
        encoder.layout.mixing,
        channels,
        &pcm[..required],
        frame_size,
    );
    let analysis: Vec<f32> = pcm
        .iter()
        .map(|&sample| f32::from(sample) * (1.0 / 32768.0))
        .collect();
    Ok(encode_projection_pcm(
        &mut encoder.ms_encoder,
        &mixed,
        frame_size,
        data,
        MultistreamAnalysisInput {
            pcm: &analysis,
            depth: 16,
        },
    )?)
}

pub fn opus_projection_encode_float(
    encoder: &mut OpusProjectionEncoder<'_>,
    pcm: &[f32],
    frame_size: usize,
    data: &mut [u8],
) -> Result<usize, OpusProjectionEncoderError> {
    let channels = encoder.layout.channels;
    let required = channels
        .checked_mul(frame_size)
        .ok_or(OpusProjectionEncoderError::BadArgument)?;
    if frame_size == 0 || pcm.len() < required {
        return Err(OpusProjectionEncoderError::BadArgument);
    }

    let mixed = mix_float(
        encoder.layout.mixing,
        channels,
        &pcm[..required],
        frame_size,
    );
    Ok(encode_projection_pcm(
        &mut encoder.ms_encoder,
        &mixed,
        frame_size,
        data,
        MultistreamAnalysisInput { pcm, depth: 24 },
    )?)
}

pub fn opus_projection_encode24(
    encoder: &mut OpusProjectionEncoder<'_>,
    pcm: &[i32],
    frame_size: usize,
    data: &mut [u8],
) -> Result<usize, OpusProjectionEncoderError> {
    let channels = encoder.layout.channels;
    let required = channels
        .checked_mul(frame_size)
        .ok_or(OpusProjectionEncoderError::BadArgument)?;
    if frame_size == 0 || pcm.len() < required {
        return Err(OpusProjectionEncoderError::BadArgument);
    }

    let mixed = mix_int24(
        encoder.layout.mixing,
        channels,
        &pcm[..required],
        frame_size,
    );
    // The pinned C projection API passes downmix_int (a 16-bit view) for its
    // 24-bit analysis input. Preserve that observable reference behavior while
    // retaining full precision in the independently mixed coding samples.
    let analysis: Vec<f32> = pcm
        .iter()
        .flat_map(|sample| {
            let bytes = sample.to_ne_bytes();
            [
                i16::from_ne_bytes([bytes[0], bytes[1]]),
                i16::from_ne_bytes([bytes[2], bytes[3]]),
            ]
        })
        .map(|sample| f32::from(sample) * (1.0 / 32768.0))
        .collect();
    Ok(encode_projection_pcm(
        &mut encoder.ms_encoder,
        &mixed,
        frame_size,
        data,
        MultistreamAnalysisInput {
            pcm: &analysis,
            depth: 24,
        },
    )?)
}

/// Projection decoder state mirroring `OpusProjectionDecoder` from the
/// reference implementation.
#[derive(Debug)]
pub struct OpusProjectionDecoder<'mode> {
    channels: usize,
    demixing_matrix: MappingMatrix,
    ms_decoder: OpusMultistreamDecoder<'mode>,
}

impl<'mode> OpusProjectionDecoder<'mode> {
    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    #[inline]
    pub fn multistream_decoder(&mut self) -> &mut OpusMultistreamDecoder<'mode> {
        &mut self.ms_decoder
    }
}

#[must_use]
pub fn opus_projection_decoder_get_size(
    channels: usize,
    streams: usize,
    coupled_streams: usize,
) -> Option<usize> {
    let nb_input_streams = streams.checked_add(coupled_streams)?;
    let matrix_size = mapping_matrix_get_size(nb_input_streams, channels)?;
    let decoder_size = opus_multistream_decoder_get_size(streams, coupled_streams)?;
    align(core::mem::size_of::<OpusProjectionDecoderLayout>())
        .checked_add(matrix_size)?
        .checked_add(decoder_size)
}

pub fn opus_projection_decoder_create(
    sample_rate: i32,
    channels: usize,
    streams: usize,
    coupled_streams: usize,
    demixing_matrix: &[u8],
) -> Result<OpusProjectionDecoder<'static>, OpusProjectionDecoderError> {
    let nb_input_streams = streams
        .checked_add(coupled_streams)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    mapping_matrix_get_size(channels, nb_input_streams)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    let expected_size = nb_input_streams
        .checked_mul(channels)
        .and_then(|cells| cells.checked_mul(core::mem::size_of::<i16>()))
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    if demixing_matrix.len() != expected_size {
        return Err(OpusProjectionDecoderError::BadArgument);
    }

    let mut matrix_data = Vec::with_capacity(nb_input_streams * channels);
    for chunk in demixing_matrix.chunks_exact(2) {
        matrix_data.push(i16::from_le_bytes([chunk[0], chunk[1]]));
    }

    let demixing_matrix = mapping_matrix_init(
        channels,
        nb_input_streams,
        0,
        &matrix_data,
        demixing_matrix.len(),
    );
    let mapping: Vec<u8> = (0..channels).map(|v| v as u8).collect();
    let ms_decoder =
        opus_multistream_decoder_create(sample_rate, channels, streams, coupled_streams, &mapping)?;

    Ok(OpusProjectionDecoder {
        channels,
        demixing_matrix,
        ms_decoder,
    })
}

pub fn opus_projection_decoder_init(
    decoder: &mut OpusProjectionDecoder<'_>,
    sample_rate: i32,
    channels: usize,
    streams: usize,
    coupled_streams: usize,
    demixing_matrix: &[u8],
) -> Result<(), OpusProjectionDecoderError> {
    let nb_input_streams = streams
        .checked_add(coupled_streams)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    mapping_matrix_get_size(channels, nb_input_streams)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    let expected_size = nb_input_streams
        .checked_mul(channels)
        .and_then(|cells| cells.checked_mul(core::mem::size_of::<i16>()))
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    if demixing_matrix.len() != expected_size {
        return Err(OpusProjectionDecoderError::BadArgument);
    }

    let mut matrix_data = Vec::with_capacity(nb_input_streams * channels);
    for chunk in demixing_matrix.chunks_exact(2) {
        matrix_data.push(i16::from_le_bytes([chunk[0], chunk[1]]));
    }

    decoder.demixing_matrix = mapping_matrix_init(
        channels,
        nb_input_streams,
        0,
        &matrix_data,
        demixing_matrix.len(),
    );
    decoder.channels = channels;
    let mapping: Vec<u8> = (0..channels).map(|v| v as u8).collect();
    decoder
        .ms_decoder
        .init(sample_rate, channels, streams, coupled_streams, &mapping)?;
    Ok(())
}

#[cfg(feature = "fixed_point")]
const OPTIONAL_CLIP: bool = false;
#[cfg(not(feature = "fixed_point"))]
const OPTIONAL_CLIP: bool = true;

pub fn opus_projection_decode(
    decoder: &mut OpusProjectionDecoder<'_>,
    data: &[u8],
    len: usize,
    pcm: &mut [i16],
    frame_size: usize,
    decode_fec: bool,
) -> Result<usize, OpusProjectionDecoderError> {
    let channels = decoder.channels;
    let required = channels
        .checked_mul(frame_size)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    if pcm.len() < required {
        return Err(OpusProjectionDecoderError::BadArgument);
    }

    pcm[..required].fill(0);
    let matrix = decoder.demixing_matrix.as_view();

    Ok(opus_multistream_decode_native_with_handler(
        &mut decoder.ms_decoder,
        data,
        len,
        pcm,
        frame_size,
        decode_fec,
        OPTIONAL_CLIP,
        |dst, dst_stride, dst_channel, src, frame_size, src_offset| {
            let Some((src_data, src_stride, native)) = src else {
                return;
            };
            if src_offset >= src_data.len() {
                return;
            }
            if let Some(native) = native {
                for frame in 0..frame_size {
                    let sample = ((i64::from(native[src_offset + frame * src_stride]) + 128) >> 8)
                        .clamp(-32768, 32767) as i32;
                    for row in 0..dst_stride {
                        let product = i32::from(matrix.cell(row, dst_channel)) * sample;
                        let index = frame * dst_stride + row;
                        dst[index] = dst[index].wrapping_add(((product + 16384) >> 15) as i16);
                    }
                }
                return;
            }
            mapping_matrix_multiply_channel_out_short(
                matrix,
                &src_data[src_offset..],
                dst_channel,
                src_stride,
                dst,
                dst_stride,
                frame_size,
            );
        },
    )?)
}

pub fn opus_projection_decode_float(
    decoder: &mut OpusProjectionDecoder<'_>,
    data: &[u8],
    len: usize,
    pcm: &mut [f32],
    frame_size: usize,
    decode_fec: bool,
) -> Result<usize, OpusProjectionDecoderError> {
    let channels = decoder.channels;
    let required = channels
        .checked_mul(frame_size)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    if pcm.len() < required {
        return Err(OpusProjectionDecoderError::BadArgument);
    }

    pcm[..required].fill(0.0);
    let matrix = decoder.demixing_matrix.as_view();

    Ok(opus_multistream_decode_native_with_handler(
        &mut decoder.ms_decoder,
        data,
        len,
        pcm,
        frame_size,
        decode_fec,
        false,
        |dst, dst_stride, dst_channel, src, frame_size, src_offset| {
            let Some((src_data, src_stride, _native)) = src else {
                return;
            };
            if src_offset >= src_data.len() {
                return;
            }
            mapping_matrix_multiply_channel_out_float(
                matrix,
                &src_data[src_offset..],
                dst_channel,
                src_stride,
                dst,
                dst_stride,
                frame_size,
            );
        },
    )?)
}

pub fn opus_projection_decode24(
    decoder: &mut OpusProjectionDecoder<'_>,
    data: &[u8],
    len: usize,
    pcm: &mut [i32],
    frame_size: usize,
    decode_fec: bool,
) -> Result<usize, OpusProjectionDecoderError> {
    let channels = decoder.channels;
    let required = channels
        .checked_mul(frame_size)
        .ok_or(OpusProjectionDecoderError::BadArgument)?;
    if pcm.len() < required {
        return Err(OpusProjectionDecoderError::BadArgument);
    }

    pcm[..required].fill(0);
    let matrix = decoder.demixing_matrix.as_view();

    Ok(opus_multistream_decode_native_with_handler(
        &mut decoder.ms_decoder,
        data,
        len,
        pcm,
        frame_size,
        decode_fec,
        false,
        |dst, dst_stride, dst_channel, src, frame_size, src_offset| {
            let Some((src_data, src_stride, native)) = src else {
                return;
            };
            if src_offset >= src_data.len() {
                return;
            }
            if let Some(native) = native {
                for frame in 0..frame_size {
                    let sample = i64::from(native[src_offset + frame * src_stride]);
                    for row in 0..dst_stride {
                        let product = i64::from(matrix.cell(row, dst_channel)) * sample;
                        let index = frame * dst_stride + row;
                        dst[index] = dst[index].wrapping_add(((product + 16384) >> 15) as i32);
                    }
                }
                return;
            }
            mapping_matrix_multiply_channel_out_int24(
                matrix,
                &src_data[src_offset..],
                dst_channel,
                src_stride,
                dst,
                dst_stride,
                frame_size,
            );
        },
    )?)
}

pub enum OpusProjectionDecoderCtlRequest<'req> {
    Multistream(OpusMultistreamDecoderCtlRequest<'req>),
}

pub fn opus_projection_decoder_ctl<'req>(
    decoder: &mut OpusProjectionDecoder<'_>,
    request: OpusProjectionDecoderCtlRequest<'req>,
) -> Result<(), OpusProjectionDecoderError> {
    match request {
        OpusProjectionDecoderCtlRequest::Multistream(req) => {
            opus_multistream_decoder_ctl(&mut decoder.ms_decoder, req)?;
        }
    }
    Ok(())
}

fn get_order_plus_one_from_channels(channels: usize) -> Option<usize> {
    // Allowed channel counts: (1 + n)^2 + 2j for n = 0..14 and j = 0 or 1.
    if !(1..=227).contains(&channels) {
        return None;
    }

    let order_plus_one = isqrt32(channels as u32) as usize;
    let acn_channels = order_plus_one.checked_mul(order_plus_one)?;
    let nondiegetic_channels = channels.checked_sub(acn_channels)?;
    if nondiegetic_channels != 0 && nondiegetic_channels != 2 {
        return None;
    }

    Some(order_plus_one)
}

fn get_streams_from_channels(channels: usize) -> (usize, usize) {
    let streams = channels.div_ceil(2);
    let coupled_streams = channels / 2;
    (streams, coupled_streams)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping_matrix::MAPPING_MATRIX_FOA_MIXING;
    use alloc::vec;
    use alloc::vec::Vec;

    #[test]
    #[cfg(all(feature = "fixed_point", not(feature = "enable_res24")))]
    fn fixed_mixing_preserves_reference_rounding() {
        let scale = 1.0 / 32768.0;
        // Col 0 of rebuilt FOA matrix is [16384, 16384, 16384, 16384, 0, 0]
        assert_eq!(
            mix_i16(MAPPING_MATRIX_FOA_MIXING, 4, &[1, 0, 0, 0], 1),
            [scale; 4]
        );
        assert_eq!(
            mix_float(MAPPING_MATRIX_FOA_MIXING, 4, &[scale, 0.0, 0.0, 0.0], 1),
            [0.0; 4]
        );
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[256, 0, 0, 0], 1),
            [scale; 4]
        );
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[1, 0, 0, 0], 1),
            [0.0; 4]
        );
        // Col 1 of rebuilt FOA matrix is [0, 0, 23170, -23170, 0, 0]
        assert_eq!(
            mix_i16(MAPPING_MATRIX_FOA_MIXING, 4, &[0, 1, 0, 0], 1),
            [0.0, 0.0, scale, -scale]
        );
        assert_eq!(
            mix_float(MAPPING_MATRIX_FOA_MIXING, 4, &[0.0, scale, 0.0, 0.0], 1),
            [0.0, 0.0, scale, -scale]
        );
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[0, 256, 0, 0], 1),
            [0.0, 0.0, scale, -scale]
        );
    }

    #[test]
    #[cfg(all(feature = "fixed_point", not(feature = "enable_res24")))]
    fn fixed16_mix_int24_saturates_extreme_inputs() {
        let pos = 32_767.0 / 32_768.0;
        let neg = -32_768.0 / 32_768.0;
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[i32::MAX; 4], 1),
            [pos, pos, pos, neg]
        );
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[i32::MIN; 4], 1),
            [neg, neg, neg, pos]
        );
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[1_000_000_000; 4], 1),
            [pos, pos, pos, neg]
        );
        assert_eq!(
            mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[-1_000_000_000; 4], 1),
            [neg, neg, neg, pos]
        );
    }

    #[test]
    #[cfg(all(feature = "fixed_point", feature = "enable_res24"))]
    fn res24_mix_int24_saturates_extreme_inputs() {
        let mixed = mix_int24(
            MAPPING_MATRIX_FOA_MIXING,
            4,
            &[i32::MAX, i32::MAX, i32::MAX, i32::MAX],
            1,
        );
        assert!(mixed.iter().all(|&sample| (-16_777_216..=16_777_216).contains(&sample)));
        assert_eq!(mixed[0], 16_777_216);

        let mixed_neg = mix_int24(
            MAPPING_MATRIX_FOA_MIXING,
            4,
            &[i32::MIN, i32::MIN, i32::MIN, i32::MIN],
            1,
        );
        assert!(
            mixed_neg
                .iter()
                .all(|&sample| (-16_777_216..=16_777_216).contains(&sample))
        );
        assert_eq!(mixed_neg[0], -16_777_216);
    }

    #[test]
    #[cfg(not(feature = "fixed_point"))]
    fn mixing_preserves_samples_below_i16_resolution() {
        let floats = mix_float(MAPPING_MATRIX_FOA_MIXING, 4, &[0.000001, 0.0, 0.0, 0.0], 1);
        assert!(floats.iter().any(|&sample| sample != 0.0));
        assert!(floats.iter().all(|sample| sample.abs() < 1.0 / 32768.0));
        let integers = mix_int24(MAPPING_MATRIX_FOA_MIXING, 4, &[1, 0, 0, 0], 1);
        assert!(integers.iter().any(|&sample| sample != 0.0));
        assert!(integers.iter().all(|sample| sample.abs() < 1.0 / 32768.0));
    }

    #[test]
    fn rejects_unhandled_mapping_family() {
        let err = projection_layout(4, 0).unwrap_err();
        assert_eq!(err, ProjectionError::BadArgument);
    }

    #[test]
    fn rejects_invalid_channel_counts() {
        let err = projection_layout(7, 3).unwrap_err();
        assert_eq!(err, ProjectionError::BadArgument);
        assert_eq!(projection_layout(1, 3).unwrap_err(), ProjectionError::Unimplemented);
        assert_eq!(projection_layout(3, 3).unwrap_err(), ProjectionError::Unimplemented);
        assert_eq!(projection_layout(196, 3).unwrap_err(), ProjectionError::Unimplemented);
    }

    #[test]
    fn computes_layout_for_foa_channels() {
        let layout = projection_layout(4, 3).expect("layout");
        assert_eq!(layout.order_plus_one, 2);
        assert_eq!(layout.streams, 2);
        assert_eq!(layout.coupled_streams, 2);
        assert_eq!(layout.mixing, MAPPING_MATRIX_FOA_MIXING);
        let demixing = layout.demixing_matrix();
        let demixing_view = demixing.as_view();
        assert_eq!(demixing_view.rows, layout.mixing.cols);
        assert_eq!(demixing_view.cols, layout.mixing.rows);
        assert_eq!(demixing_view.gain_db, 0);
        for row in 0..demixing_view.rows {
            for col in 0..demixing_view.cols {
                assert_eq!(demixing_view.cell(row, col), layout.mixing.cell(col, row));
            }
        }
        // Ensure size helpers use the aligned matrix footprint.
        assert!(layout.mixing_matrix_size_bytes > 0);
        assert!(layout.demixing_matrix_size_bytes > 0);
    }

    #[test]
    fn writes_demixing_subset_in_expected_order() {
        let layout = projection_layout(4, 3).expect("layout");
        let mut buffer = vec![0u8; layout.demixing_subset_size_bytes().unwrap()];
        write_demixing_matrix_subset(&layout, &mut buffer).expect("write");

        let nb_input_streams = layout.streams + layout.coupled_streams;
        let decoded: Vec<i16> = buffer
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        let demixing = layout.demixing_matrix();
        let demixing_view = demixing.as_view();
        let mut expected = Vec::new();
        for input_stream in 0..nb_input_streams {
            for channel in 0..layout.channels {
                expected.push(demixing_view.cell(channel, input_stream));
                assert_eq!(
                    demixing_view.cell(channel, input_stream),
                    layout.demixing_cell(channel, input_stream)
                );
            }
        }

        assert_eq!(decoded, expected);
    }

    #[test]
    fn demixing_helpers_export_metadata_and_matrix() {
        let layout = projection_layout(9, 3).expect("layout");

        let size = demixing_matrix_size(&layout).expect("size");
        let expected_size = layout.demixing_subset_size_bytes().unwrap();
        assert_eq!(size, expected_size);

        let gain = demixing_matrix_gain(&layout);
        assert_eq!(gain, 0);
        assert_eq!(gain, layout.demixing_gain_db());

        let mut buffer = vec![0u8; size];
        write_demixing_matrix_subset(&layout, &mut buffer).expect("matrix");

        let decoded: Vec<i16> = buffer
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]))
            .collect();

        let nb_input_streams = layout.streams + layout.coupled_streams;
        let mut expected = Vec::new();
        for input_stream in 0..nb_input_streams {
            for channel in 0..layout.channels {
                expected.push(layout.demixing_cell(channel, input_stream));
            }
        }

        assert_eq!(decoded, expected);
    }

    #[test]
    fn decoder_rejects_oversized_matrix_without_panicking() {
        let oversized = vec![0u8; 196 * 196 * 2];
        assert_eq!(
            opus_projection_decoder_create(48_000, 196, 98, 98, &oversized).unwrap_err(),
            OpusProjectionDecoderError::BadArgument
        );
        assert!(opus_projection_decoder_get_size(196, 98, 98).is_none());
    }

    #[test]
    fn demixing_matrix_rejects_mismatched_buffer_size() {
        let layout = projection_layout(4, 3).expect("layout");
        let size = layout.demixing_subset_size_bytes().unwrap();
        let mut buffer = vec![0u8; size - 1];

        let err = write_demixing_matrix_subset(&layout, &mut buffer).unwrap_err();
        assert_eq!(err, ProjectionError::BadArgument);
    }

    #[test]
    fn projection_encoder_and_decoder_round_trip_silence() {
        let (mut encoder, streams, coupled) =
            opus_projection_ambisonics_encoder_create(48_000, 4, 3, 2048).expect("encoder");
        assert_eq!(streams, 2);
        assert_eq!(coupled, 2);

        let mut matrix_size = 0usize;
        opus_projection_encoder_ctl(
            &mut encoder,
            OpusProjectionEncoderCtlRequest::GetDemixingMatrixSize(&mut matrix_size),
        )
        .expect("ctl");
        assert_eq!(matrix_size, 4 * 4 * 2);

        let mut demix = vec![0u8; matrix_size];
        opus_projection_encoder_ctl(
            &mut encoder,
            OpusProjectionEncoderCtlRequest::GetDemixingMatrix(demix.as_mut_slice()),
        )
        .expect("ctl");

        let mut decoder =
            opus_projection_decoder_create(48_000, 4, streams, coupled, &demix).expect("decoder");

        let pcm_in = vec![0i16; 4 * 960];
        let mut packet = vec![0u8; 4000];
        let len = opus_projection_encode(&mut encoder, &pcm_in, 960, &mut packet).expect("encode");
        assert!(len > 0);

        let mut pcm_out = vec![0i16; 4 * 960];
        let decoded = opus_projection_decode(&mut decoder, &packet, len, &mut pcm_out, 960, false)
            .expect("decode");
        assert_eq!(decoded, 960);

        let mapping = [0u8, 1, 2, 3];
        let mut ms_decoder =
            opus_multistream_decoder_create(48_000, 4, streams, coupled, &mapping).expect("ms");
        let mut ms_pcm = vec![0i16; 4 * 960];
        let ms_decoded = crate::opus_multistream::opus_multistream_decode(
            &mut ms_decoder,
            &packet,
            len,
            &mut ms_pcm,
            960,
            false,
        )
        .expect("ms decode");
        assert_eq!(ms_decoded, decoded);
    }
}
