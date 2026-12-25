/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use super::*;
use crate::ffmpeg::ffmpeg_decoder_shim::load_system_library;
use crate::ffmpeg::ffmpeg_video_decoder::FFmpegVideoDecoder;
use crate::ffmpeg::system_ffmpeg_decoders::create_system_ffmpeg_video_decoder;
use crate::platform_features::initialize_video_decoder_server_features;
use crate::tests::hardware_decode_test_harness::{
    HardwareDecoding, VIDEO_DECODER_SERVER_FEATURES, expect_every_frame_across_a_size_change,
    expect_every_frame_exported, open_hardware_decoding, open_video_track, sample_count_of,
};
use crate::tests::skip_unless_decoders_are_required;
use libmedia_rust::decoder_error::DecoderErrorCategory;

fn create_v4l2_decoder(codec_id: CodecID, codec_initialization_data: &[u8]) -> DecoderErrorOr<Box<dyn VideoDecoder>> {
    crate::ffi::load_bundled_ffmpeg().unwrap();
    load_system_library();
    initialize_video_decoder_server_features(VIDEO_DECODER_SERVER_FEATURES);
    V4L2DecoderDevice::find_for_process();
    V4L2VideoDecoder::try_create(codec_id, codec_initialization_data)
}

fn create_software_decoder(
    codec_id: CodecID,
    codec_initialization_data: &[u8],
) -> DecoderErrorOr<Box<dyn VideoDecoder>> {
    if codec_id == CodecID::VP9 {
        FFmpegVideoDecoder::try_create(codec_id, codec_initialization_data)
    } else {
        create_system_ffmpeg_video_decoder(codec_id, codec_initialization_data)
    }
}

// The luma and then the chroma of a frame, without padding and with the chroma interleaved.
fn pixels_of(frame: &VideoFrame) -> Vec<u8> {
    let width = frame.width() as usize;
    let height = frame.height() as usize;
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    let mut pixels = Vec::new();

    if let Some(surface) = frame.surface() {
        let dma_buf = surface.dma_buf();
        let pitch = dma_buf.planes[0].pitch as usize;
        let chroma_offset = dma_buf.planes[1].offset as usize;
        let size = chroma_offset + pitch * chroma_height;
        // SAFETY: This maps new memory, at an address the kernel chooses.
        let data = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ,
                libc::MAP_SHARED,
                dma_buf.objects[0].0.as_raw_fd(),
                0,
            )
        };
        assert_ne!(data, libc::MAP_FAILED);
        // SAFETY: The mapping is of this size, and the decoder does not write to a frame that is held.
        let mapping = unsafe { ak::slice_from_raw_parts(data.cast::<u8>(), size) };
        for row in 0..height {
            pixels.extend_from_slice(&mapping[row * pitch..][..width]);
        }
        for row in 0..chroma_height {
            pixels.extend_from_slice(&mapping[chroma_offset + row * pitch..][..chroma_width * 2]);
        }
        // SAFETY: This is the mapping made above, which nothing refers to anymore.
        unsafe { libc::munmap(data, size) };
        return pixels;
    }

    let layout = frame.plane_layout_in_buffer().unwrap();
    let mapping = frame.pixel_buffer().unwrap().map_read_only().unwrap().to_vec();
    pixels.extend_from_slice(&mapping[..layout.y_size]);
    for index in 0..layout.u_size {
        pixels.push(mapping[layout.u_offset + index]);
        pixels.push(mapping[layout.v_offset + index]);
    }
    pixels
}

fn software_decoding(path: &str, codec_id: CodecID) -> HardwareDecoding {
    open_hardware_decoding("software", path, codec_id, create_software_decoder).expect("a software decoder")
}

// Both codecs define decoding exactly, so every pixel has to be the same as in software.
fn expect_the_pixels_of_software_decoding(path: &str, codec_id: CodecID) {
    let Some(mut hardware) = open_hardware_decoding("V4L2", path, codec_id, create_v4l2_decoder) else {
        return;
    };
    let mut software = software_decoding(path, codec_id);
    let mut count = 0;
    loop {
        let software_frame = match software.next_frame() {
            Ok(frame) => frame,
            Err(error) => {
                assert_eq!(error.category(), DecoderErrorCategory::EndOfStream);
                let error = hardware.next_frame().err().expect("no more frames than in software");
                assert_eq!(
                    error.category(),
                    DecoderErrorCategory::EndOfStream,
                    "{}",
                    error.description()
                );
                break;
            }
        };
        let hardware_frame = hardware
            .next_frame()
            .unwrap_or_else(|error| panic!("{path}: frame {count}: {}", error.description()));
        assert_eq!(
            hardware_frame.timestamp(),
            software_frame.timestamp(),
            "{path}: frame {count}"
        );
        assert_eq!(hardware_frame.size(), software_frame.size(), "{path}: frame {count}");
        assert!(hardware_frame.surface().is_some());
        assert!(
            pixels_of(&hardware_frame) == pixels_of(&software_frame),
            "{path}: frame {count} differs"
        );
        count += 1;
    }
    assert!(count > 0);
    eprintln!("{path}: {count} frames are the same as in software");
}

#[test]
fn frames_have_the_pixels_of_software_decoding() {
    for (path, codec_id) in [
        ("./avc.mp4", CodecID::H264),
        ("./avc_in_matroska.mkv", CodecID::H264),
        ("./hevc_open_gop.mp4", CodecID::H265),
        ("./h265_keyframe_resize.mkv", CodecID::H265),
        ("./vp9_in_webm.webm", CodecID::VP9),
        ("./vp9_odd_size.webm", CodecID::VP9),
        ("./vp9_resize.webm", CodecID::VP9),
        ("./vp9_inter_frame_resize.webm", CodecID::VP9),
        ("./vp9_clamp_reference_mvs.webm", CodecID::VP9),
        ("./vp9_4k.webm", CodecID::VP9),
        ("./big_buck_bunny_5s.webm", CodecID::VP9),
    ] {
        expect_the_pixels_of_software_decoding(path, codec_id);
    }
}

#[test]
fn frames_are_exported_as_linear_nv12() {
    for (path, codec_id) in [("./avc.mp4", CodecID::H264), ("./vp9_in_webm.webm", CodecID::VP9)] {
        expect_every_frame_exported("V4L2", path, codec_id, create_v4l2_decoder, 8, v4l2::PIX_FMT_NV12);
    }
}

#[test]
fn size_changes_keep_the_frames_around_them() {
    for (path, codec_id, count, first, second) in [
        ("./vp9_resize.webm", CodecID::VP9, 2, (320, 240), (640, 480)),
        ("./h265_keyframe_resize.mkv", CodecID::H265, 20, (320, 240), (256, 160)),
    ] {
        expect_every_frame_across_a_size_change(
            "V4L2",
            path,
            codec_id,
            create_v4l2_decoder,
            count,
            Size::new(first.0, first.1),
            Size::new(second.0, second.1),
        );
    }
}

#[test]
fn a_flush_starts_the_stream_over() {
    let path = "./big_buck_bunny_5s.webm";
    let Some(mut first) = open_hardware_decoding("V4L2", path, CodecID::VP9, create_v4l2_decoder) else {
        return;
    };
    let mut expected = Vec::new();
    for _ in 0..5 {
        let frame = first.next_frame().unwrap();
        expected.push((frame.timestamp(), pixels_of(&frame)));
    }

    let mut decoder = first.decoder;
    // A frame that is held while the decoder starts over keeps its pixels.
    let held_frame = decoder.take_next_output(&ColorMetadata::default(), None).ok();
    let held_pixels = held_frame.as_deref().map(pixels_of);
    for flush in 0..5 {
        let started_at = Instant::now();
        decoder.flush();
        let mut demuxed = crate::tests::hardware_decode_test_harness::open_video_track(path);
        for (timestamp, pixels) in &expected {
            let frame = loop {
                match decoder.take_next_output(&ColorMetadata::default(), None) {
                    Ok(frame) => break frame,
                    Err(error) => assert_eq!(error.category(), DecoderErrorCategory::NeedsMoreInput),
                }
                decoder
                    .receive_coded_data(&demuxed.next_sample(), DecodeIntent::Output)
                    .unwrap();
            };
            assert_eq!(frame.timestamp(), *timestamp);
            assert!(pixels_of(&frame) == *pixels);
        }
        eprintln!("flush {flush}: 5 frames after {:?}", started_at.elapsed());
    }
    assert_eq!(held_frame.as_deref().map(pixels_of), held_pixels);
}

// The frames' consumer holds every surface it may, and the decoder has to wait for it rather than fail.
#[test]
fn held_frames_make_the_decoder_wait() {
    let path = "./big_buck_bunny_5s.webm";
    let Some(mut decoding) = open_hardware_decoding("V4L2", path, CodecID::VP9, create_v4l2_decoder) else {
        return;
    };
    let mut held = Vec::new();
    let error = loop {
        match decoding.next_frame() {
            Ok(frame) => held.push(frame),
            Err(error) => break error,
        }
    };
    assert_eq!(error.category(), DecoderErrorCategory::TryAgain);
    assert_eq!(held.len(), VideoSurfaceBudget::MAX_HELD_SURFACE_COUNT as usize);
    std::thread::sleep(STALL_TIMEOUT + StdDuration::from_secs(1));

    let mut frame_count = held.len();
    held.clear();
    let mut frames = Vec::new();
    let error = decoding.decode_all(&mut frames);
    assert_eq!(
        error.category(),
        DecoderErrorCategory::EndOfStream,
        "{}",
        error.description()
    );
    frame_count += frames.len();
    assert_eq!(frame_count, sample_count_of(path));
}

#[test]
fn streams_the_gpu_could_not_sample_are_left_to_other_decoders() {
    V4L2DecoderDevice::find_for_process();
    if V4L2DecoderDevice::the().is_none() {
        skip_unless_decoders_are_required("No V4L2 decoder");
        return;
    }
    for (path, codec_id) in [
        ("./hevc_10bit.mp4", CodecID::H265),
        ("./h264_422.mp4", CodecID::H264),
        ("./vp9_hdr10_plus_in_block_additions.webm", CodecID::VP9),
    ] {
        assert!(
            open_refused(path, codec_id),
            "{path} was decoded although it is not 8-bit 4:2:0"
        );
    }
}

fn open_refused(path: &str, codec_id: CodecID) -> bool {
    let mut demuxed = crate::tests::hardware_decode_test_harness::open_video_track(path);
    let sample = demuxed.next_sample();
    let configuration = sample.new_codec_configuration().unwrap_or_default();
    let error = match create_v4l2_decoder(codec_id, configuration) {
        Ok(mut decoder) => decoder.receive_coded_data(&sample, DecodeIntent::Output).err(),
        Err(error) => Some(error),
    };
    error.is_some_and(|error| error.category() == DecoderErrorCategory::NotImplemented)
}

#[test]
fn a_damaged_stream_does_not_hang() {
    let path = "./big_buck_bunny_5s.webm";
    let Some(decoding) = open_hardware_decoding("V4L2", path, CodecID::VP9, create_v4l2_decoder) else {
        return;
    };
    let mut decoder = decoding.decoder;
    let mut demuxed = decoding.demuxed;
    let mut index = 0usize;
    while let Ok(sample) = demuxed.reader.get_next_sample_for_track() {
        index += 1;
        let mut data = sample.data().to_vec();
        if index % 7 == 3 {
            let half = data.len() / 2;
            data[half..].fill(0xa5);
        }
        let damaged = CodedFrame::new(
            sample.codec_id(),
            sample.presentation_timestamp(),
            sample.decode_timestamp(),
            sample.duration(),
            sample.flags(),
            data.into_boxed_slice(),
            None,
        );
        if let Err(error) = decoder.receive_coded_data(&damaged, DecodeIntent::Output) {
            eprintln!("the decoder gave up after {index} frames: {}", error.description());
            return;
        }
        while decoder.take_next_output(&ColorMetadata::default(), None).is_ok() {}
    }
    decoder.signal_end_of_stream();
    let mut count = 0;
    while decoder.take_next_output(&ColorMetadata::default(), None).is_ok() {
        count += 1;
    }
    eprintln!("drained {count} frames of a damaged stream");
}

#[test]
fn spatial_layers_need_another_decoder() {
    let key_picture = open_video_track("./vp9_spatial_svc_720p.webm").next_sample();
    let Ok(mut decoder) = create_v4l2_decoder(CodecID::VP9, key_picture.new_codec_configuration().unwrap_or_default())
    else {
        skip_unless_decoders_are_required(format_args!("No V4L2 decoder for VP9"));
        return;
    };
    let result = decoder.receive_coded_data(&key_picture, DecodeIntent::Output);
    assert_eq!(
        result.map_err(|error| error.category()),
        Err(DecoderErrorCategory::NotImplemented)
    );
}
