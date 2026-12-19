/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use crate::v4l2::videodev2 as v4l2;
use libmedia_rust::codec_id::CodecID;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;

// A stateful memory-to-memory video decoder, such as the ones of phone SoCs, that puts out linear NV12.
pub struct V4L2DecoderDevice {
    path: PathBuf,
    card: String,
    coded_formats: Vec<CodedFormat>,
}

struct CodedFormat {
    pixel_format: u32,
    minimum_size: (u32, u32),
    maximum_size: (u32, u32),
}

static PROCESS_DEVICE: OnceLock<Option<V4L2DecoderDevice>> = OnceLock::new();

pub fn pixel_format_for(codec_id: CodecID) -> Option<u32> {
    match codec_id {
        CodecID::H264 => Some(v4l2::PIX_FMT_H264),
        CodecID::H265 => Some(v4l2::PIX_FMT_HEVC),
        CodecID::VP9 => Some(v4l2::PIX_FMT_VP9),
        _ => None,
    }
}

impl V4L2DecoderDevice {
    // Looks for the machine's decoder, unless the process has done so. It runs before the process is sandboxed, as the
    // sandbox allows the decoder's device file alone.
    pub fn find_for_process() -> Option<&'static V4L2DecoderDevice> {
        PROCESS_DEVICE.get_or_init(find_decoder).as_ref()
    }

    // None unless the process has looked for a decoder and found one.
    pub fn the() -> Option<&'static V4L2DecoderDevice> {
        PROCESS_DEVICE.get()?.as_ref()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn card(&self) -> &str {
        &self.card
    }

    pub fn decodes(&self, codec_id: CodecID) -> bool {
        self.coded_format(codec_id).is_some()
    }

    pub fn decodes_size(&self, codec_id: CodecID, width: u32, height: u32) -> bool {
        self.coded_format(codec_id).is_some_and(|format| {
            width >= format.minimum_size.0
                && height >= format.minimum_size.1
                && width <= format.maximum_size.0
                && height <= format.maximum_size.1
        })
    }

    // Each opening of the device file is a decoding session of its own.
    pub fn open(&self) -> io::Result<OpenDevice> {
        OpenDevice::open(&self.path)
    }

    fn coded_format(&self, codec_id: CodecID) -> Option<&CodedFormat> {
        let pixel_format = pixel_format_for(codec_id)?;
        self.coded_formats
            .iter()
            .find(|format| format.pixel_format == pixel_format)
    }
}

// Cameras have video devices too, and opening one can power its hardware up, so the devices whose names say that they
// decode are looked at first.
fn find_decoder() -> Option<V4L2DecoderDevice> {
    let mut devices: Vec<(bool, String)> = std::fs::read_dir("/sys/class/video4linux")
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.starts_with("video"))
        .map(|name| {
            let description = std::fs::read_to_string(format!("/sys/class/video4linux/{name}/name"));
            let names_a_decoder = description.is_ok_and(|description| description.to_lowercase().contains("dec"));
            (!names_a_decoder, name)
        })
        .collect();
    devices.sort();
    devices
        .into_iter()
        .find_map(|(_, name)| describe_decoder(Path::new("/dev").join(name)))
}

fn describe_decoder(path: PathBuf) -> Option<V4L2DecoderDevice> {
    let device = OpenDevice::open(&path).ok()?;
    let mut capability = v4l2::Capability::default();
    device.request(v4l2::VIDIOC_QUERYCAP, &mut capability).ok()?;
    let mut capabilities = capability.capabilities;
    if (capabilities & v4l2::CAP_DEVICE_CAPS) != 0 {
        capabilities = capability.device_caps;
    }
    if (capabilities & v4l2::CAP_VIDEO_M2M_MPLANE) == 0 || (capabilities & v4l2::CAP_STREAMING) == 0 {
        return None;
    }
    // An encoder takes NV12 rather than putting it out.
    if !device
        .formats(v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE)
        .contains(&v4l2::PIX_FMT_NV12)
    {
        return None;
    }
    let coded_formats: Vec<_> = device
        .formats(v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE)
        .into_iter()
        .filter(|format| [v4l2::PIX_FMT_H264, v4l2::PIX_FMT_HEVC, v4l2::PIX_FMT_VP9].contains(format))
        .filter_map(|format| device.describe_coded_format(format))
        .collect();
    if coded_formats.is_empty() {
        return None;
    }
    let card_length = capability.card.iter().position(|&byte| byte == 0).unwrap_or(32);
    Some(V4L2DecoderDevice {
        path,
        card: String::from_utf8_lossy(&capability.card[..card_length]).into_owned(),
        coded_formats,
    })
}

pub struct DequeuedBuffer {
    pub index: u32,
    pub flags: u32,
    pub bytes_used: u32,
    pub key: u64,
}

pub struct OpenDevice {
    file: File,
}

impl OpenDevice {
    fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)?;
        Ok(Self { file })
    }

    pub fn raw_fd(&self) -> i32 {
        self.file.as_raw_fd()
    }

    // The argument must be of the type that the request was made for.
    fn request<Argument>(&self, request: u32, argument: &mut Argument) -> io::Result<()> {
        assert_eq!(((request >> 16) & 0x3fff) as usize, size_of::<Argument>());
        loop {
            // SAFETY: The request's number holds the size of the argument, which the caller lends for the call.
            let result = unsafe { libc::ioctl(self.raw_fd(), request as _, std::ptr::from_mut(argument)) };
            if result >= 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    fn formats(&self, buffer_type: u32) -> Vec<u32> {
        let mut formats = Vec::new();
        for index in 0..64 {
            let mut description = v4l2::FormatDescription {
                index,
                buffer_type,
                ..Default::default()
            };
            if self.request(v4l2::VIDIOC_ENUM_FMT, &mut description).is_err() {
                break;
            }
            formats.push(description.pixel_format);
        }
        formats
    }

    fn describe_coded_format(&self, pixel_format: u32) -> Option<CodedFormat> {
        let mut sizes = v4l2::FrameSizeEnumeration {
            pixel_format,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_ENUM_FRAMESIZES, &mut sizes).ok()?;
        if sizes.kind == v4l2::FRMSIZE_TYPE_DISCRETE {
            return None;
        }
        Some(CodedFormat {
            pixel_format,
            minimum_size: (sizes.minimum_width, sizes.minimum_height),
            maximum_size: (sizes.maximum_width, sizes.maximum_height),
        })
    }

    pub fn format(&self, buffer_type: u32) -> io::Result<v4l2::MultiplanarPixelFormat> {
        let mut format = v4l2::Format {
            buffer_type,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_G_FMT, &mut format)?;
        Ok(format.pixels)
    }

    pub fn set_coded_format(&self, pixel_format: u32, width: u32, height: u32) -> io::Result<()> {
        let mut format = v4l2::Format {
            buffer_type: v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE,
            ..Default::default()
        };
        format.pixels.width = width;
        format.pixels.height = height;
        format.pixels.pixel_format = pixel_format;
        format.pixels.field = v4l2::FIELD_NONE;
        format.pixels.plane_count = 1;
        self.request(v4l2::VIDIOC_S_FMT, &mut format)?;
        if format.pixels.pixel_format != pixel_format {
            return Err(io::Error::other("The decoder did not take the coded format"));
        }
        Ok(())
    }

    // Where the visible picture lies in the decoded frames, as left, top, width and height.
    pub fn visible_rectangle(&self) -> io::Result<(i32, i32, u32, u32)> {
        let mut selection = v4l2::Selection {
            buffer_type: v4l2::BUF_TYPE_VIDEO_CAPTURE,
            target: v4l2::SEL_TGT_COMPOSE,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_G_SELECTION, &mut selection)?;
        Ok((selection.left, selection.top, selection.width, selection.height))
    }

    pub fn minimum_capture_buffer_count(&self) -> io::Result<u32> {
        let mut control = v4l2::Control {
            id: v4l2::CID_MIN_BUFFERS_FOR_CAPTURE,
            value: 0,
        };
        self.request(v4l2::VIDIOC_G_CTRL, &mut control)?;
        Ok(control.value.max(1) as u32)
    }

    pub fn subscribe_to_event(&self, event_type: u32) -> io::Result<()> {
        let mut subscription = v4l2::EventSubscription {
            event_type,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_SUBSCRIBE_EVENT, &mut subscription)
    }

    pub fn dequeue_event(&self) -> Option<u32> {
        let mut event = v4l2::Event::default();
        self.request(v4l2::VIDIOC_DQEVENT, &mut event).ok()?;
        Some(event.event_type)
    }

    // Returns how many buffers the driver made, which can differ from the count. Zero frees them.
    pub fn request_buffers(&self, buffer_type: u32, count: u32) -> io::Result<u32> {
        let mut buffers = v4l2::RequestBuffers {
            count,
            buffer_type,
            memory: v4l2::MEMORY_MMAP,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_REQBUFS, &mut buffers)?;
        Ok(buffers.count)
    }

    pub fn map_buffer(&self, buffer_type: u32, index: u32) -> io::Result<MappedBuffer> {
        let mut plane = v4l2::Plane::default();
        self.buffer_request(v4l2::VIDIOC_QUERYBUF, buffer_type, index, 0, &mut plane)?;
        MappedBuffer::map(&self.file, plane.memory_offset, plane.length as usize)
    }

    pub fn export_buffer(&self, buffer_type: u32, index: u32) -> io::Result<OwnedFd> {
        let mut export = v4l2::ExportBuffer {
            buffer_type,
            index,
            flags: (libc::O_CLOEXEC | libc::O_RDONLY) as u32,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_EXPBUF, &mut export)?;
        // SAFETY: The request succeeded, so it opened this descriptor for us.
        Ok(unsafe { OwnedFd::from_raw_fd(export.fd) })
    }

    // The decoder copies the key of a coded buffer, in the form of a timestamp, to the frame it decodes from it.
    pub fn queue_buffer(&self, buffer_type: u32, index: u32, bytes_used: u32, key: u64) -> io::Result<()> {
        let mut plane = v4l2::Plane {
            bytes_used,
            ..Default::default()
        };
        self.buffer_request(v4l2::VIDIOC_QBUF, buffer_type, index, key, &mut plane)?;
        Ok(())
    }

    // None when no buffer is ready.
    pub fn dequeue_buffer(&self, buffer_type: u32) -> io::Result<Option<DequeuedBuffer>> {
        let mut plane = v4l2::Plane::default();
        match self.buffer_request(v4l2::VIDIOC_DQBUF, buffer_type, 0, 0, &mut plane) {
            Ok(buffer) => Ok(Some(DequeuedBuffer {
                index: buffer.index,
                flags: buffer.flags,
                bytes_used: plane.bytes_used,
                key: key_of_timestamp(buffer.timestamp_seconds, buffer.timestamp_microseconds),
            })),
            // The decoder answers EPIPE after the last buffer before a new format or the end of the stream.
            Err(error) if matches!(error.raw_os_error(), Some(libc::EAGAIN | libc::EPIPE)) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn start_streaming(&self, buffer_type: u32) -> io::Result<()> {
        self.request(v4l2::VIDIOC_STREAMON, &mut (buffer_type as i32))
    }

    pub fn stop_streaming(&self, buffer_type: u32) -> io::Result<()> {
        self.request(v4l2::VIDIOC_STREAMOFF, &mut (buffer_type as i32))
    }

    // The frames that are still in the decoder come out after this, and then a buffer marked as the last.
    pub fn start_draining(&self) -> io::Result<()> {
        let mut command = v4l2::DecoderCommand {
            command: v4l2::DEC_CMD_STOP,
            ..Default::default()
        };
        self.request(v4l2::VIDIOC_DECODER_CMD, &mut command)
    }

    fn buffer_request(
        &self,
        request: u32,
        buffer_type: u32,
        index: u32,
        key: u64,
        plane: &mut v4l2::Plane,
    ) -> io::Result<v4l2::Buffer> {
        let (timestamp_seconds, timestamp_microseconds) = timestamp_of_key(key);
        let mut buffer = v4l2::Buffer {
            index,
            buffer_type,
            bytes_used: 0,
            flags: 0,
            field: v4l2::FIELD_NONE,
            padding: 0,
            timestamp_seconds,
            timestamp_microseconds,
            timecode: [0; 4],
            sequence: 0,
            memory: v4l2::MEMORY_MMAP,
            planes: plane,
            length: 1,
            reserved: 0,
            request_fd: 0,
            end_padding: 0,
        };
        self.request(request, &mut buffer)?;
        Ok(buffer)
    }
}

const MICROSECONDS_PER_SECOND: u64 = 1_000_000;

fn timestamp_of_key(key: u64) -> (i64, i64) {
    (
        (key / MICROSECONDS_PER_SECOND) as i64,
        (key % MICROSECONDS_PER_SECOND) as i64,
    )
}

fn key_of_timestamp(seconds: i64, microseconds: i64) -> u64 {
    (seconds as u64)
        .wrapping_mul(MICROSECONDS_PER_SECOND)
        .wrapping_add(microseconds as u64)
}

pub struct MappedBuffer {
    data: NonNull<u8>,
    size: usize,
}

// SAFETY: The mapping can be written and unmapped from any thread.
unsafe impl Send for MappedBuffer {}

impl MappedBuffer {
    fn map(file: &File, offset: u32, size: usize) -> io::Result<Self> {
        // SAFETY: This maps new memory, at an address the kernel chooses.
        let data = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                libc::off_t::from(offset),
            )
        };
        if data == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            data: NonNull::new(data.cast()).expect("a mapping is never at address zero"),
            size,
        })
    }

    // Returns whether the bytes fit. The buffer must not be queued.
    pub fn write(&mut self, bytes: &[u8]) -> bool {
        if bytes.len() > self.size {
            return false;
        }
        // SAFETY: The mapping has room for the bytes, as checked above, and belongs to this alone.
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), self.data.as_ptr(), bytes.len()) };
        true
    }
}

impl Drop for MappedBuffer {
    fn drop(&mut self) {
        // SAFETY: This is the mapping made in map(), which nothing refers to anymore.
        unsafe { libc::munmap(self.data.as_ptr().cast(), self.size) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_survive_the_trip_through_a_timestamp() {
        for key in [0, 1, 999_999, 1_000_000, 1_000_001, 123_456_789_012] {
            let (seconds, microseconds) = timestamp_of_key(key);
            assert!((0..1_000_000).contains(&microseconds));
            assert_eq!(key_of_timestamp(seconds, microseconds), key);
        }
    }
}
