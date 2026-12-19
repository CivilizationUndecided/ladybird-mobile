/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use libmedia_rust::codec_id::CodecID;
use libmedia_rust::codecs::nal_unit::{FrameNALUnitIterator, NALUnitFraming, configuration_is_annex_b};
use libmedia_rust::codecs::{h264, h265, vp9};
use libmedia_rust::coded_frame::CodedFrame;
use libmedia_rust::color::coding_independent_code_points::CodingIndependentCodePoints;
use libmedia_rust::decoder_error::{DecoderError, DecoderErrorCategory, DecoderErrorOr};

const START_CODE: [u8; 4] = [0, 0, 0, 1];

// What the stream's own headers last said of its pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PictureFormat {
    // None until a header has given it.
    pub size: Option<(u32, u32)>,
    pub is_8_bit_yuv420: bool,
    pub cicp: CodingIndependentCodePoints,
}

// Turns the coded frames of a container into the byte stream that a V4L2 decoder takes: H.264 and H.265 in the format of
// Annex B, with the parameter sets of the configuration record ahead of the first frame that needs them, and VP9 as it
// is.
pub struct BitstreamConverter {
    codec_id: CodecID,
    framing: NALUnitFraming,
    parameter_sets: Vec<u8>,
    parameter_sets_are_due: bool,
    picture_format: PictureFormat,
}

impl BitstreamConverter {
    pub fn new(codec_id: CodecID, configuration: &[u8]) -> DecoderErrorOr<Self> {
        let mut converter = Self {
            codec_id,
            framing: NALUnitFraming::AnnexB,
            parameter_sets: Vec::new(),
            parameter_sets_are_due: true,
            picture_format: PictureFormat {
                size: None,
                is_8_bit_yuv420: true,
                cicp: CodingIndependentCodePoints::default(),
            },
        };
        converter.set_configuration(configuration)?;
        Ok(converter)
    }

    pub fn picture_format(&self) -> &PictureFormat {
        &self.picture_format
    }

    // A decoder that starts over has forgotten the parameter sets.
    pub fn restart(&mut self) {
        self.parameter_sets_are_due = true;
    }

    fn set_configuration(&mut self, configuration: &[u8]) -> DecoderErrorOr<()> {
        self.parameter_sets_are_due = true;
        self.parameter_sets.clear();
        self.framing = NALUnitFraming::AnnexB;
        if self.codec_id == CodecID::VP9 || configuration_is_annex_b(self.codec_id, configuration) {
            return Ok(());
        }

        let invalid_record =
            || DecoderError::with_description(DecoderErrorCategory::Corrupted, "The configuration record is invalid");
        let mut parameter_sets = Vec::new();
        if self.codec_id == CodecID::H264 {
            let sets =
                h264::parse_parameter_sets_from_configuration_record(configuration).ok_or_else(invalid_record)?;
            self.framing = sets.nal_unit_framing();
            for nal_unit in sets.sequence.iter().chain(&sets.picture) {
                self.append_nal_unit(nal_unit, &mut parameter_sets);
            }
        } else {
            let sets =
                h265::parse_parameter_sets_from_configuration_record(configuration).ok_or_else(invalid_record)?;
            self.framing = sets.nal_unit_framing();
            for nal_unit in sets.video.iter().chain(&sets.sequence).chain(&sets.picture) {
                self.append_nal_unit(nal_unit, &mut parameter_sets);
            }
        }
        self.parameter_sets = parameter_sets;
        Ok(())
    }

    pub fn convert(&mut self, coded_frame: &CodedFrame) -> DecoderErrorOr<Vec<u8>> {
        if let Some(configuration) = coded_frame.new_codec_configuration()
            && !configuration.is_empty()
        {
            self.set_configuration(configuration)?;
        }

        let data = coded_frame.data();
        if self.codec_id == CodecID::VP9 {
            if vp9::starts_with_keyframe(data)
                && let Some(header) = vp9::parse_frame_header(data)
            {
                self.picture_format = PictureFormat {
                    size: Some((header.size.width() as u32, header.size.height() as u32)),
                    is_8_bit_yuv420: header.profile == 0,
                    cicp: header.color_parameters.cicp,
                };
            }
            return Ok(data.to_vec());
        }

        let mut converted = Vec::with_capacity(data.len().saturating_add(self.parameter_sets.len()).saturating_add(64));
        if std::mem::take(&mut self.parameter_sets_are_due) {
            converted.extend_from_slice(&self.parameter_sets);
        }
        let mut nal_units = FrameNALUnitIterator::new(data, self.framing);
        for nal_unit in &mut nal_units {
            self.append_nal_unit(nal_unit, &mut converted);
        }
        if nal_units.has_error() {
            return Err(DecoderError::with_description(
                DecoderErrorCategory::Corrupted,
                "A NAL unit does not fit in its frame",
            ));
        }
        Ok(converted)
    }

    fn append_nal_unit(&mut self, nal_unit: &[u8], converted: &mut Vec<u8>) {
        const H264_SEQUENCE_PARAMETER_SET: u8 = 7;
        const H265_VIDEO_PARAMETER_SET: u8 = 32;
        const H265_SEQUENCE_PARAMETER_SET: u8 = 33;

        let mut nal_unit_type = 0;
        if self.codec_id == CodecID::H264 {
            if nal_unit
                .first()
                .is_some_and(|header| header & 0x1f == H264_SEQUENCE_PARAMETER_SET)
                && let Some(set) = h264::parse_sequence_parameter_set(nal_unit)
            {
                self.picture_format = PictureFormat {
                    size: Some((set.width, set.height)),
                    is_8_bit_yuv420: set.chroma_format_idc == 1 && set.bit_depth_luma == 8,
                    cicp: set.cicp,
                };
            }
        } else {
            let Some(header) = h265::parse_nal_unit_header(nal_unit) else {
                return;
            };
            // The layers above the base, such as one with the picture's alpha, would not decode.
            if header.nuh_layer_id != 0 {
                return;
            }
            nal_unit_type = header.nal_unit_type;
            if nal_unit_type == H265_SEQUENCE_PARAMETER_SET
                && let Some(set) = h265::parse_sequence_parameter_set(nal_unit)
            {
                self.picture_format = PictureFormat {
                    size: Some((set.width, set.height)),
                    is_8_bit_yuv420: set.chroma_format_idc == 1 && set.bit_depth_luma == 8,
                    cicp: set.cicp,
                };
            }
        }

        converted.extend_from_slice(&START_CODE);
        let start = converted.len();
        converted.extend_from_slice(nal_unit);
        if self.codec_id == CodecID::H265 && nal_unit_type == H265_VIDEO_PARAMETER_SET {
            h265::restrict_video_parameter_set_to_base_layer(&mut converted[start..]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ak::time::Duration;
    use libmedia_rust::frame_flags::FrameFlags;

    fn coded_frame(codec_id: CodecID, data: &[u8], configuration: Option<&[u8]>) -> CodedFrame {
        CodedFrame::new(
            codec_id,
            Duration::zero(),
            Duration::zero(),
            Duration::zero(),
            FrameFlags::Keyframe,
            data.into(),
            configuration.map(Into::into),
        )
    }

    fn h264_record() -> &'static [u8] {
        h264::representative_configuration_record_for_profile(h264::Profile::High)
    }

    #[test]
    fn h264_parameter_sets_precede_only_the_first_frame() {
        let mut converter = BitstreamConverter::new(CodecID::H264, h264_record()).unwrap();
        let sets = h264::parse_parameter_sets_from_configuration_record(h264_record()).unwrap();
        assert_eq!(sets.nal_unit_length_size, 4);
        let mut expected = Vec::new();
        for set in sets.sequence.iter().chain(&sets.picture) {
            expected.extend_from_slice(&START_CODE);
            expected.extend_from_slice(set);
        }
        expected.extend_from_slice(&[0, 0, 0, 1, 0x65, 0xaa]);

        let frame = coded_frame(CodecID::H264, &[0, 0, 0, 2, 0x65, 0xaa], None);
        assert_eq!(converter.convert(&frame).unwrap(), expected);
        assert_eq!(converter.convert(&frame).unwrap(), [0, 0, 0, 1, 0x65, 0xaa]);
        converter.restart();
        assert_eq!(converter.convert(&frame).unwrap(), expected);
        assert!(converter.picture_format().size.is_some());
        assert!(converter.picture_format().is_8_bit_yuv420);
    }

    #[test]
    fn an_annex_b_stream_keeps_its_nal_units() {
        let mut converter = BitstreamConverter::new(CodecID::H264, &[]).unwrap();
        let frame = coded_frame(CodecID::H264, &[0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x65, 0xaa], None);
        assert_eq!(
            converter.convert(&frame).unwrap(),
            [0, 0, 0, 1, 0x09, 0xf0, 0, 0, 0, 1, 0x65, 0xaa]
        );
    }

    #[test]
    fn a_nal_unit_longer_than_its_frame_is_refused() {
        let mut converter = BitstreamConverter::new(CodecID::H264, h264_record()).unwrap();
        let frame = coded_frame(CodecID::H264, &[0, 0, 0, 9, 0x65, 0xaa], None);
        assert_eq!(
            converter.convert(&frame).unwrap_err().category(),
            DecoderErrorCategory::Corrupted
        );
    }

    #[test]
    fn h265_enhancement_layers_are_left_out() {
        let mut converter = BitstreamConverter::new(CodecID::H265, &[]).unwrap();
        // A slice of the base layer, and one of layer 1.
        let frame = coded_frame(
            CodecID::H265,
            &[0, 0, 1, 0x26, 0x01, 0xaa, 0, 0, 1, 0x26, 0x09, 0xbb],
            None,
        );
        assert_eq!(converter.convert(&frame).unwrap(), [0, 0, 0, 1, 0x26, 0x01, 0xaa]);
    }
}
