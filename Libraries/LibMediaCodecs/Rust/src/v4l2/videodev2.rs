/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// The part of linux/videodev2.h that decoding with a stateful memory-to-memory decoder uses, as it lays out on 64-bit
// systems.

pub const BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
pub const BUF_TYPE_VIDEO_CAPTURE_MPLANE: u32 = 9;
pub const BUF_TYPE_VIDEO_OUTPUT_MPLANE: u32 = 10;

pub const CAP_VIDEO_M2M_MPLANE: u32 = 0x0000_4000;
pub const CAP_STREAMING: u32 = 0x0400_0000;
pub const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

pub const MEMORY_MMAP: u32 = 1;
pub const FIELD_NONE: u32 = 1;

pub const BUF_FLAG_ERROR: u32 = 0x0000_0040;
pub const BUF_FLAG_LAST: u32 = 0x0010_0000;

pub const EVENT_EOS: u32 = 2;
pub const EVENT_SOURCE_CHANGE: u32 = 5;

pub const DEC_CMD_STOP: u32 = 1;
pub const SEL_TGT_COMPOSE: u32 = 0x0100;
pub const CID_MIN_BUFFERS_FOR_CAPTURE: u32 = 0x0098_0927;

pub const PIX_FMT_H264: u32 = u32::from_le_bytes(*b"H264");
pub const PIX_FMT_HEVC: u32 = u32::from_le_bytes(*b"HEVC");
pub const PIX_FMT_VP9: u32 = u32::from_le_bytes(*b"VP90");
// DRM names this format by the same code.
pub const PIX_FMT_NV12: u32 = u32::from_le_bytes(*b"NV12");

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Capability {
    pub driver: [u8; 16],
    pub card: [u8; 32],
    pub bus_info: [u8; 32],
    pub version: u32,
    pub capabilities: u32,
    pub device_caps: u32,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FormatDescription {
    pub index: u32,
    pub buffer_type: u32,
    pub flags: u32,
    pub description: [u8; 32],
    pub pixel_format: u32,
    pub mbus_code: u32,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct FrameSizeEnumeration {
    pub index: u32,
    pub pixel_format: u32,
    pub kind: u32,
    // For a discrete size, only the first two are set, to the width and height.
    pub minimum_width: u32,
    pub maximum_width: u32,
    pub step_width: u32,
    pub minimum_height: u32,
    pub maximum_height: u32,
    pub step_height: u32,
    pub reserved: [u32; 2],
}

pub const FRMSIZE_TYPE_DISCRETE: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PlaneFormat {
    pub size_image: u32,
    pub bytes_per_line: u32,
    pub reserved: [u16; 6],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct MultiplanarPixelFormat {
    pub width: u32,
    pub height: u32,
    pub pixel_format: u32,
    pub field: u32,
    pub colorspace: u32,
    pub planes: [PlaneFormat; 8],
    pub plane_count: u8,
    pub flags: u8,
    pub ycbcr_encoding: u8,
    pub quantization: u8,
    pub transfer_function: u8,
    pub reserved: [u8; 7],
}

#[repr(C, align(8))]
#[derive(Clone, Copy, Default)]
pub struct Format {
    pub buffer_type: u32,
    pub padding: u32,
    pub pixels: MultiplanarPixelFormat,
    pub rest_of_union: [u8; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RequestBuffers {
    pub count: u32,
    pub buffer_type: u32,
    pub memory: u32,
    pub capabilities: u32,
    pub flags: u8,
    pub reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Plane {
    pub bytes_used: u32,
    pub length: u32,
    // The offset to map, in the low half of the union on a little-endian system.
    pub memory_offset: u32,
    pub rest_of_union: u32,
    pub data_offset: u32,
    pub reserved: [u32; 11],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Buffer {
    pub index: u32,
    pub buffer_type: u32,
    pub bytes_used: u32,
    pub flags: u32,
    pub field: u32,
    pub padding: u32,
    pub timestamp_seconds: i64,
    pub timestamp_microseconds: i64,
    pub timecode: [u32; 4],
    pub sequence: u32,
    pub memory: u32,
    pub planes: *mut Plane,
    pub length: u32,
    pub reserved: u32,
    pub request_fd: i32,
    pub end_padding: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ExportBuffer {
    pub buffer_type: u32,
    pub index: u32,
    pub plane: u32,
    pub flags: u32,
    pub fd: i32,
    pub reserved: [u32; 11],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Control {
    pub id: u32,
    pub value: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct EventSubscription {
    pub event_type: u32,
    pub id: u32,
    pub flags: u32,
    pub reserved: [u32; 5],
}

#[repr(C, align(8))]
#[derive(Clone, Copy, Default)]
pub struct Event {
    pub event_type: u32,
    pub padding: u32,
    pub data: [u64; 8],
    pub pending: u32,
    pub sequence: u32,
    pub timestamp: [i64; 2],
    pub id: u32,
    pub reserved: [u32; 8],
}

#[repr(C, align(8))]
#[derive(Clone, Copy, Default)]
pub struct DecoderCommand {
    pub command: u32,
    pub flags: u32,
    pub data: [u64; 8],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Selection {
    pub buffer_type: u32,
    pub target: u32,
    pub flags: u32,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub reserved: [u32; 9],
}

const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;

const fn request<Argument>(direction: u32, number: u32) -> u32 {
    (direction << 30) | ((size_of::<Argument>() as u32) << 16) | ((b'V' as u32) << 8) | number
}

pub const VIDIOC_QUERYCAP: u32 = request::<Capability>(IOC_READ, 0);
pub const VIDIOC_ENUM_FMT: u32 = request::<FormatDescription>(IOC_READ | IOC_WRITE, 2);
pub const VIDIOC_G_FMT: u32 = request::<Format>(IOC_READ | IOC_WRITE, 4);
pub const VIDIOC_S_FMT: u32 = request::<Format>(IOC_READ | IOC_WRITE, 5);
pub const VIDIOC_REQBUFS: u32 = request::<RequestBuffers>(IOC_READ | IOC_WRITE, 8);
pub const VIDIOC_QUERYBUF: u32 = request::<Buffer>(IOC_READ | IOC_WRITE, 9);
pub const VIDIOC_QBUF: u32 = request::<Buffer>(IOC_READ | IOC_WRITE, 15);
pub const VIDIOC_EXPBUF: u32 = request::<ExportBuffer>(IOC_READ | IOC_WRITE, 16);
pub const VIDIOC_DQBUF: u32 = request::<Buffer>(IOC_READ | IOC_WRITE, 17);
pub const VIDIOC_STREAMON: u32 = request::<i32>(IOC_WRITE, 18);
pub const VIDIOC_STREAMOFF: u32 = request::<i32>(IOC_WRITE, 19);
pub const VIDIOC_G_CTRL: u32 = request::<Control>(IOC_READ | IOC_WRITE, 27);
pub const VIDIOC_ENUM_FRAMESIZES: u32 = request::<FrameSizeEnumeration>(IOC_READ | IOC_WRITE, 74);
pub const VIDIOC_DQEVENT: u32 = request::<Event>(IOC_READ, 89);
pub const VIDIOC_SUBSCRIBE_EVENT: u32 = request::<EventSubscription>(IOC_WRITE, 90);
pub const VIDIOC_G_SELECTION: u32 = request::<Selection>(IOC_READ | IOC_WRITE, 94);
pub const VIDIOC_DECODER_CMD: u32 = request::<DecoderCommand>(IOC_READ | IOC_WRITE, 96);

// The numbers that the kernel's header gives on 64-bit systems. Each holds the size of its argument.
const _: () = {
    assert!(VIDIOC_QUERYCAP == 0x8068_5600);
    assert!(VIDIOC_ENUM_FMT == 0xc040_5602);
    assert!(VIDIOC_G_FMT == 0xc0d0_5604);
    assert!(VIDIOC_S_FMT == 0xc0d0_5605);
    assert!(VIDIOC_REQBUFS == 0xc014_5608);
    assert!(VIDIOC_QUERYBUF == 0xc058_5609);
    assert!(VIDIOC_QBUF == 0xc058_560f);
    assert!(VIDIOC_EXPBUF == 0xc040_5610);
    assert!(VIDIOC_DQBUF == 0xc058_5611);
    assert!(VIDIOC_STREAMON == 0x4004_5612);
    assert!(VIDIOC_STREAMOFF == 0x4004_5613);
    assert!(VIDIOC_G_CTRL == 0xc008_561b);
    assert!(VIDIOC_ENUM_FRAMESIZES == 0xc02c_564a);
    assert!(VIDIOC_DQEVENT == 0x8088_5659);
    assert!(VIDIOC_SUBSCRIBE_EVENT == 0x4020_565a);
    assert!(VIDIOC_G_SELECTION == 0xc040_565e);
    assert!(VIDIOC_DECODER_CMD == 0xc048_5660);
    assert!(size_of::<Plane>() == 64);
};
