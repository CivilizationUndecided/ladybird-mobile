/*
 * Copyright (c) 2026-present, the Ladybird developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

use crate::platform_features::{PlatformFeature, process_feature_is_enabled};
use crate::v4l2::bitstream::BitstreamConverter;
use crate::v4l2::device::{MappedBuffer, OpenDevice, V4L2DecoderDevice, pixel_format_for};
use crate::v4l2::videodev2 as v4l2;
use crate::video_bitstream_analysis::VideoBitstreamAnalysis;
use crate::video_surface_budget::VideoSurfaceBudget;
use ak::time::Duration;
use libipc_rust::wire::File as IPCFile;
use libmedia_rust::codec_id::CodecID;
use libmedia_rust::codec_parameters::{ParsedCodec, parse_configuration_record};
use libmedia_rust::codecs::vp9;
use libmedia_rust::coded_frame::CodedFrame;
use libmedia_rust::color::coding_independent_code_points::CodingIndependentCodePoints;
use libmedia_rust::color::color_metadata::ColorMetadata;
use libmedia_rust::decoder_capabilities::DecoderCapabilities;
use libmedia_rust::decoder_error::{DecoderError, DecoderErrorCategory, DecoderErrorOr};
use libmedia_rust::gfx::{IntSize, Size};
use libmedia_rust::subsampling::Subsampling;
use libmedia_rust::video_bitstream_metadata::VideoBitstreamMetadata;
use libmedia_rust::video_decoder::{
    DecodeCompletedCallback, DecodeCompletion, DecodeIntent, StorageFreedCallback, VideoDecoder,
};
use libmedia_rust::video_frame::VideoFrame;
use libmedia_rust::video_surface::{LinuxDmaBufHandle, LinuxDmaBufPlane, VideoSurface};
use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration as StdDuration, Instant};

const DRM_FORMAT_MOD_LINEAR: u64 = 0;

const CODED_BUFFER_COUNT: u32 = 4;
// Decoded frames that wait to be taken, beside the ones that are held elsewhere and the ones the decoder needs.
const SPARE_CAPTURE_BUFFER_COUNT: u32 = 3;
const MAXIMUM_BUFFER_COUNT: u32 = 32;
// Coded frames that wait for a coded buffer before the submitting thread has to wait too.
const MAXIMUM_WAITING_INPUT_COUNT: usize = 8;
// Frames that the decoder never put out stop being kept once this many later ones have gone in.
const MAXIMUM_FRAMES_AWAITING_OUTPUT: u64 = 256;
// A decoder that has all it needs and does nothing for this long has stalled, and the stream goes to another.
const STALL_TIMEOUT: StdDuration = StdDuration::from_secs(3);

struct Input {
    key: u64,
    data: Vec<u8>,
}

#[derive(Clone, Copy)]
struct FrameInformation {
    timestamp: Duration,
    duration: Duration,
    intent: DecodeIntent,
    high_dynamic_range_metadata: ColorMetadata,
    cicp: CodingIndependentCodePoints,
}

struct DecodedOutput {
    surface: Arc<VideoSurface>,
    contents: Arc<HeldBuffer>,
    information: FrameInformation,
    size: Size<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EndOfStream {
    NotReached,
    Requested,
    Reached,
}

struct State {
    // Goes up with each flush. The decoder thread starts over when it sees a new one.
    generation: u64,
    inputs: VecDeque<Input>,
    // The coded buffers that the decoder has not given back.
    inputs_in_decoder: usize,
    frames_awaiting_output: BTreeMap<u64, FrameInformation>,
    completed: VecDeque<DecodedOutput>,
    released_buffers: Vec<BufferName>,
    end_of_stream: EndOfStream,
    failure: Option<DecoderError>,
    should_stop: bool,
    caller_is_waiting: bool,
    decode_completed_callback: Option<DecodeCompletedCallback>,
}

impl State {
    fn has_any_decode_in_progress(&self) -> bool {
        !self.inputs.is_empty()
            || self.inputs_in_decoder > 0
            || !self.completed.is_empty()
            || self.failure.is_some()
            || self.end_of_stream == EndOfStream::Requested
    }

    fn report(&self, completion: DecodeCompletion) {
        if !self.caller_is_waiting
            && let Some(callback) = &self.decode_completed_callback
        {
            callback(completion);
        }
    }
}

struct Shared {
    state: Mutex<State>,
    condition: Condvar,
    // An eventfd that wakes the decoder thread.
    wake_descriptor: OwnedFd,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn wake_decoder_thread(&self) {
        let one = 1u64;
        // SAFETY: An eventfd takes the eight bytes of an integer. It can only refuse them when a wake is pending anyway.
        unsafe {
            libc::write(
                self.wake_descriptor.as_raw_fd(),
                (&raw const one).cast(),
                size_of::<u64>(),
            )
        };
    }

    fn clear_wakes(&self) {
        let mut count = 0u64;
        // SAFETY: An eventfd gives the eight bytes of an integer, or none, as it does not block.
        unsafe {
            libc::read(
                self.wake_descriptor.as_raw_fd(),
                (&raw mut count).cast(),
                size_of::<u64>(),
            )
        };
    }
}

// Names a buffer apart from those of the same index that the decoder made before or after it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct BufferName {
    queue_id: u64,
    index: u32,
}

// Keeps a frame's buffer from being decoded into again until this is dropped.
struct HeldBuffer {
    shared: Arc<Shared>,
    name: BufferName,
}

impl Drop for HeldBuffer {
    fn drop(&mut self) {
        // NB: So nothing may drop one of these with the state locked.
        self.shared.lock().released_buffers.push(self.name);
        self.shared.wake_decoder_thread();
    }
}

struct CaptureQueue {
    id: u64,
    surfaces: Vec<Arc<VideoSurface>>,
    visible_size: Size<u32>,
    minimum_buffer_count: usize,
    queued_count: usize,
}

struct Session {
    device: OpenDevice,
    coded_buffers: Vec<MappedBuffer>,
    free_coded_buffers: Vec<u32>,
    capture: Option<CaptureQueue>,
    source_change_is_pending: bool,
    last_buffer_was_seen: bool,
    is_draining: bool,
    last_progress: Instant,
}

fn device_error(action: &str, error: &io::Error) -> DecoderError {
    // This category hands the stream to the next decoder, which decodes in software.
    DecoderError::format(
        DecoderErrorCategory::NotImplemented,
        format_args!("The V4L2 decoder could not {action}: {error}"),
    )
}

fn unsupported(description: &str) -> DecoderError {
    DecoderError::with_description(DecoderErrorCategory::NotImplemented, description)
}

impl Session {
    fn start(device: OpenDevice, pixel_format: u32, size: Option<(u32, u32)>) -> DecoderErrorOr<Self> {
        let coded = v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE;
        let (width, height) = size.unwrap_or((1920, 1080));
        device
            .set_coded_format(pixel_format, width, height)
            .map_err(|error| device_error("take the coded format", &error))?;
        device
            .subscribe_to_event(v4l2::EVENT_SOURCE_CHANGE)
            .map_err(|error| device_error("report format changes", &error))?;

        let count = device
            .request_buffers(coded, CODED_BUFFER_COUNT)
            .map_err(|error| device_error("allocate coded buffers", &error))?;
        let mut coded_buffers = Vec::new();
        for index in 0..count {
            let buffer = device
                .map_buffer(coded, index)
                .map_err(|error| device_error("map a coded buffer", &error))?;
            coded_buffers.push(buffer);
        }
        device
            .start_streaming(coded)
            .map_err(|error| device_error("start taking coded data", &error))?;
        Ok(Self {
            device,
            coded_buffers,
            free_coded_buffers: (0..count).collect(),
            capture: None,
            source_change_is_pending: false,
            last_buffer_was_seen: false,
            is_draining: false,
            last_progress: Instant::now(),
        })
    }

    fn queue_input(&mut self, input: &Input) -> DecoderErrorOr<()> {
        let index = self
            .free_coded_buffers
            .pop()
            .expect("the caller checked for a free buffer");
        if !self.coded_buffers[index as usize].write(&input.data) {
            return Err(unsupported("A coded frame is larger than the V4L2 decoder's buffers"));
        }
        self.device
            .queue_buffer(
                v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE,
                index,
                input.data.len() as u32,
                input.key,
            )
            .map_err(|error| device_error("take a coded frame", &error))?;
        self.last_progress = Instant::now();
        Ok(())
    }

    fn queue_capture_buffer(&mut self, name: BufferName) -> DecoderErrorOr<()> {
        let Some(capture) = self.capture.as_mut().filter(|capture| capture.id == name.queue_id) else {
            return Ok(());
        };
        self.device
            .queue_buffer(v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE, name.index, 0, 0)
            .map_err(|error| device_error("take a buffer back", &error))?;
        capture.queued_count = capture.queued_count.saturating_add(1);
        self.last_progress = Instant::now();
        Ok(())
    }

    // Makes the buffers for the format that the decoder found in the stream. Frames in the buffers of the previous
    // format stay valid for as long as they are held, since their dma-bufs keep the memory.
    fn set_up_capture(&mut self) -> DecoderErrorOr<()> {
        static NEXT_QUEUE_ID: AtomicU64 = AtomicU64::new(0);

        let capture_type = v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE;
        if self.capture.take().is_some() {
            self.device
                .stop_streaming(capture_type)
                .and_then(|()| self.device.request_buffers(capture_type, 0))
                .map_err(|error| device_error("give up the buffers of the previous format", &error))?;
        }

        let format = self
            .device
            .format(capture_type)
            .map_err(|error| device_error("describe the decoded frames", &error))?;
        if format.pixel_format != v4l2::PIX_FMT_NV12 || format.plane_count != 1 {
            return Err(unsupported("The V4L2 decoder does not decode this stream to NV12"));
        }
        let (left, top, visible_width, visible_height) = self
            .device
            .visible_rectangle()
            .map_err(|error| device_error("describe the visible picture", &error))?;
        let pitch = format.planes[0].bytes_per_line;
        if left != 0
            || top != 0
            || visible_width == 0
            || visible_height == 0
            || visible_width > pitch
            || visible_height > format.height
        {
            return Err(unsupported(
                "The visible picture is not at the start of the decoded frame",
            ));
        }

        let minimum_count = self
            .device
            .minimum_capture_buffer_count()
            .map_err(|error| device_error("say how many buffers it needs", &error))?;
        let wanted_count = minimum_count
            .saturating_add(VideoSurfaceBudget::MAX_HELD_SURFACE_COUNT)
            .saturating_add(SPARE_CAPTURE_BUFFER_COUNT)
            .min(MAXIMUM_BUFFER_COUNT);
        let count = self
            .device
            .request_buffers(capture_type, wanted_count)
            .map_err(|error| device_error("allocate buffers for decoded frames", &error))?;

        let mut surfaces = Vec::new();
        for index in 0..count {
            let dma_buf = self
                .device
                .export_buffer(capture_type, index)
                .map_err(|error| device_error("export a decoded frame", &error))?;
            let handle = LinuxDmaBufHandle {
                size: IntSize::new(pitch as i32, format.height as i32),
                drm_format: v4l2::PIX_FMT_NV12,
                modifier: DRM_FORMAT_MOD_LINEAR,
                objects: vec![IPCFile(dma_buf)],
                planes: vec![
                    LinuxDmaBufPlane {
                        object_index: 0,
                        offset: 0,
                        pitch,
                    },
                    LinuxDmaBufPlane {
                        object_index: 0,
                        offset: pitch.saturating_mul(format.height),
                        pitch,
                    },
                ],
            };
            let surface = VideoSurface::create_from_dma_buf(next_surface_id(), handle)
                .map_err(|_| unsupported("Could not make a surface of a decoded frame"))?;
            surfaces.push(Arc::new(surface));
        }

        let id = NEXT_QUEUE_ID.fetch_add(1, Ordering::Relaxed);
        self.capture = Some(CaptureQueue {
            id,
            surfaces,
            visible_size: Size::new(visible_width, visible_height),
            minimum_buffer_count: minimum_count as usize,
            queued_count: 0,
        });
        for index in 0..count {
            self.queue_capture_buffer(BufferName { queue_id: id, index })?;
        }
        self.device
            .start_streaming(capture_type)
            .map_err(|error| device_error("start decoding", &error))
    }

    fn dequeue_events(&mut self) {
        while let Some(event_type) = self.device.dequeue_event() {
            if event_type == v4l2::EVENT_SOURCE_CHANGE {
                self.source_change_is_pending = true;
                self.last_progress = Instant::now();
            }
        }
    }

    // The kernel answers a poll at once when a device has no buffers, or is past its last one.
    fn is_worth_polling(&self, end_of_stream: EndOfStream) -> bool {
        if end_of_stream == EndOfStream::Reached {
            return false;
        }
        self.free_coded_buffers.len() < self.coded_buffers.len()
            || self.capture.as_ref().is_some_and(|capture| capture.queued_count > 0)
    }

    // A decoder that lacks buffers to decode into waits for frames to be released, which can take any time.
    fn has_all_it_needs_to_decode(&self) -> bool {
        (self.is_draining || self.free_coded_buffers.len() < self.coded_buffers.len())
            && self
                .capture
                .as_ref()
                .is_none_or(|capture| capture.queued_count >= capture.minimum_buffer_count)
    }
}

// Surfaces are told apart by their IDs across decoder processes too, so the IDs start at a random number.
fn next_surface_id() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    static NEXT_ID: std::sync::OnceLock<AtomicU64> = std::sync::OnceLock::new();
    NEXT_ID
        .get_or_init(|| AtomicU64::new(RandomState::new().build_hasher().finish()))
        .fetch_add(1, Ordering::Relaxed)
}

// The decoder's thread. It alone talks to the device.
struct DecoderThread {
    shared: Arc<Shared>,
    device: &'static V4L2DecoderDevice,
    pixel_format: u32,
    // The session that the decoder was created with, until the first coded frame starts it.
    opened_device: Option<OpenDevice>,
    coded_size: Arc<Mutex<Option<(u32, u32)>>>,
    session: Option<Session>,
    generation: u64,
}

impl DecoderThread {
    fn run(mut self) {
        loop {
            let mut has_failed;
            let end_of_stream;
            {
                let state = self.shared.lock();
                if state.should_stop {
                    return;
                }
                has_failed = state.failure.is_some();
                if state.generation != self.generation {
                    self.generation = state.generation;
                    drop(state);
                    // A new session has none of the old one's frames or errors. Closing the old one ends it.
                    self.session = None;
                    continue;
                }
                end_of_stream = state.end_of_stream;
            }

            if !has_failed && let Err(error) = self.make_progress() {
                self.session = None;
                self.fail(error);
                has_failed = true;
            }
            if has_failed {
                self.shared.lock().released_buffers.clear();
            }
            if let Err(error) = self.wait(end_of_stream) {
                self.session = None;
                self.fail(device_error("be waited for", &error));
            }
        }
    }

    fn fail(&self, error: DecoderError) {
        let mut state = self.shared.lock();
        if state.generation != self.generation {
            return;
        }
        state.inputs.clear();
        state.inputs_in_decoder = 0;
        if state.failure.is_none() {
            state.failure = Some(error);
        }
        state.report(DecodeCompletion::ProducedOutput);
        self.shared.condition.notify_all();
    }

    fn make_progress(&mut self) -> DecoderErrorOr<()> {
        if self.session.is_none() {
            {
                let mut state = self.shared.lock();
                state.released_buffers.clear();
                if state.inputs.is_empty() {
                    if state.end_of_stream == EndOfStream::Requested && state.generation == self.generation {
                        state.end_of_stream = EndOfStream::Reached;
                        state.report(DecodeCompletion::ProducedOutput);
                        self.shared.condition.notify_all();
                    }
                    return Ok(());
                }
            }
            let device = match self.opened_device.take() {
                Some(device) => device,
                None => self
                    .device
                    .open()
                    .map_err(|error| device_error("be opened again", &error))?,
            };
            let size = *self.coded_size.lock().unwrap();
            self.session = Some(Session::start(device, self.pixel_format, size)?);
        }

        self.session.as_mut().unwrap().dequeue_events();
        self.take_back_coded_buffers()?;
        self.take_decoded_frames()?;

        let session = self.session.as_mut().unwrap();
        if session.last_buffer_was_seen {
            // The event that tells a new format from the end of the stream comes before the last buffer does.
            session.dequeue_events();
        }
        if session.source_change_is_pending && (session.capture.is_none() || session.last_buffer_was_seen) {
            session.source_change_is_pending = false;
            session.last_buffer_was_seen = false;
            session.set_up_capture()?;
        } else if session.last_buffer_was_seen && session.is_draining {
            let mut state = self.shared.lock();
            if state.generation == self.generation && state.end_of_stream != EndOfStream::Reached {
                state.end_of_stream = EndOfStream::Reached;
                state.report(DecodeCompletion::ProducedOutput);
                self.shared.condition.notify_all();
            }
            return Ok(());
        }

        self.requeue_released_buffers()?;
        self.queue_inputs()?;

        let session = self.session.as_mut().unwrap();
        if session.has_all_it_needs_to_decode() && session.last_progress.elapsed() >= STALL_TIMEOUT {
            return Err(unsupported("The V4L2 decoder stalled"));
        }
        Ok(())
    }

    fn take_back_coded_buffers(&mut self) -> DecoderErrorOr<()> {
        let session = self.session.as_mut().unwrap();
        let mut count = 0usize;
        while let Some(buffer) = session
            .device
            .dequeue_buffer(v4l2::BUF_TYPE_VIDEO_OUTPUT_MPLANE)
            .map_err(|error| device_error("give a coded buffer back", &error))?
        {
            session.free_coded_buffers.push(buffer.index);
            count = count.saturating_add(1);
        }
        if count == 0 {
            return Ok(());
        }
        session.last_progress = Instant::now();

        let mut state = self.shared.lock();
        if state.generation != self.generation {
            return Ok(());
        }
        state.inputs_in_decoder = state.inputs_in_decoder.saturating_sub(count);
        if !state.has_any_decode_in_progress() {
            state.report(DecodeCompletion::ProducedNothing);
        }
        self.shared.condition.notify_all();
        Ok(())
    }

    fn take_decoded_frames(&mut self) -> DecoderErrorOr<()> {
        loop {
            let session = self.session.as_mut().unwrap();
            let Some(capture) = session.capture.as_mut() else {
                return Ok(());
            };
            let Some(buffer) = session
                .device
                .dequeue_buffer(v4l2::BUF_TYPE_VIDEO_CAPTURE_MPLANE)
                .map_err(|error| device_error("put out a decoded frame", &error))?
            else {
                return Ok(());
            };
            session.last_progress = Instant::now();
            capture.queued_count = capture.queued_count.saturating_sub(1);
            if (buffer.flags & v4l2::BUF_FLAG_LAST) != 0 {
                session.last_buffer_was_seen = true;
            }

            let name = BufferName {
                queue_id: capture.id,
                index: buffer.index,
            };
            let surface = capture.surfaces[buffer.index as usize].clone();
            let size = capture.visible_size;
            let has_picture = buffer.bytes_used > 0 && (buffer.flags & v4l2::BUF_FLAG_ERROR) == 0;

            let mut state = self.shared.lock();
            if state.generation != self.generation {
                return Ok(());
            }
            let information = if buffer.bytes_used > 0 {
                state.frames_awaiting_output.remove(&buffer.key)
            } else {
                None
            };
            if let Some(information) = information
                && has_picture
                && information.intent == DecodeIntent::Output
            {
                state.completed.push_back(DecodedOutput {
                    surface,
                    contents: Arc::new(HeldBuffer {
                        shared: self.shared.clone(),
                        name,
                    }),
                    information,
                    size,
                });
                state.report(DecodeCompletion::ProducedOutput);
                self.shared.condition.notify_all();
                continue;
            }
            drop(state);
            // A queue past its last buffer takes no more until it is set up again.
            if !session.last_buffer_was_seen {
                session.queue_capture_buffer(name)?;
            }
        }
    }

    fn requeue_released_buffers(&mut self) -> DecoderErrorOr<()> {
        let released_buffers = std::mem::take(&mut self.shared.lock().released_buffers);
        let session = self.session.as_mut().unwrap();
        for name in released_buffers {
            session.queue_capture_buffer(name)?;
        }
        Ok(())
    }

    fn queue_inputs(&mut self) -> DecoderErrorOr<()> {
        let session = self.session.as_mut().unwrap();
        loop {
            let mut state = self.shared.lock();
            if state.generation != self.generation {
                return Ok(());
            }
            if state.inputs.is_empty() {
                // Draining starts once the decoder has read all it was given. It knows the stream's format by then, and
                // no new one can turn up. Firmware of Qualcomm's decoders marks the last frame of a format and the last
                // of the stream alike, so its driver takes one for the other when both are due.
                let should_drain = state.end_of_stream == EndOfStream::Requested
                    && !session.is_draining
                    && session.free_coded_buffers.len() == session.coded_buffers.len()
                    && session.capture.is_some()
                    && !session.source_change_is_pending;
                drop(state);
                if should_drain {
                    session
                        .device
                        .start_draining()
                        .map_err(|error| device_error("be drained", &error))?;
                    session.is_draining = true;
                    session.last_progress = Instant::now();
                }
                return Ok(());
            }
            if session.free_coded_buffers.is_empty() {
                return Ok(());
            }
            let input = state.inputs.pop_front().unwrap();
            state.inputs_in_decoder = state.inputs_in_decoder.saturating_add(1);
            self.shared.condition.notify_all();
            drop(state);
            session.queue_input(&input)?;
        }
    }

    fn wait(&self, end_of_stream: EndOfStream) -> io::Result<()> {
        let mut descriptors = [
            libc::pollfd {
                fd: self.shared.wake_descriptor.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: -1,
                events: libc::POLLIN | libc::POLLOUT | libc::POLLPRI,
                revents: 0,
            },
        ];
        let mut timeout = -1;
        if let Some(session) = &self.session
            && session.is_worth_polling(end_of_stream)
        {
            descriptors[1].fd = session.device.raw_fd();
            if session.has_all_it_needs_to_decode() {
                timeout = 500;
            }
        }
        // SAFETY: The descriptors are lent for the call, and poll() leaves out the ones that are negative.
        let result = unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as libc::nfds_t, timeout) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
        if descriptors[0].revents != 0 {
            self.shared.clear_wakes();
        }
        if (descriptors[1].revents & libc::POLLERR) != 0 && (descriptors[1].revents & libc::POLLPRI) == 0 {
            return Err(io::Error::other("its session has failed"));
        }
        Ok(())
    }
}

fn may_decode(device: &V4L2DecoderDevice, codec: &ParsedCodec) -> bool {
    if !process_feature_is_enabled(PlatformFeature::V4L2Video) || !device.decodes(codec.codec_id()) {
        return false;
    }
    // GPUs commonly cannot sample the decoders' linear 10-bit frames, so only 8-bit streams are decoded.
    match codec.codec_id() {
        CodecID::H264 => codec
            .h264_parameters()
            .is_none_or(|parameters| match parameters.profile_idc {
                // Only the constrained baseline profile, which constraint_set1_flag marks, lacks the tools for lossy
                // networks that hardware leaves out.
                66 => (parameters.constraint_set_flags & 0x40) != 0,
                77 | 100 => true,
                _ => false,
            }),
        CodecID::H265 => codec
            .h265_parameters()
            .is_none_or(|parameters| parameters.profile_idc <= 1),
        CodecID::VP9 => codec.vp9_parameters().is_none_or(|parameters| parameters.profile == 0),
        _ => false,
    }
}

// Decodes through a V4L2 stateful decoder, whose firmware parses the stream, into buffers that the GPU samples without a
// copy.
pub struct V4L2VideoDecoder {
    name: String,
    device: &'static V4L2DecoderDevice,
    codec_id: CodecID,
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    surface_budget: Arc<VideoSurfaceBudget>,
    converter: BitstreamConverter,
    coded_size: Arc<Mutex<Option<(u32, u32)>>>,
    bitstream_analysis: VideoBitstreamAnalysis,
    next_key: u64,
}

impl V4L2VideoDecoder {
    pub fn capabilities(codec: &ParsedCodec) -> Option<DecoderCapabilities> {
        let device = V4L2DecoderDevice::the()?;
        may_decode(device, codec).then_some(DecoderCapabilities {
            smooth: true,
            power_efficient: true,
        })
    }

    pub fn try_create(codec_id: CodecID, codec_initialization_data: &[u8]) -> DecoderErrorOr<Box<dyn VideoDecoder>> {
        let Some(device) = V4L2DecoderDevice::the() else {
            return Err(unsupported("No V4L2 device can decode video in this process"));
        };
        let codec =
            parse_configuration_record(codec_id, codec_initialization_data).unwrap_or(ParsedCodec::new(codec_id));
        let Some(pixel_format) = pixel_format_for(codec_id).filter(|_| may_decode(device, &codec)) else {
            return Err(DecoderError::format(
                DecoderErrorCategory::NotImplemented,
                format_args!("The V4L2 decoder cannot decode this stream of codec {codec_id}"),
            ));
        };
        let converter = BitstreamConverter::new(codec_id, codec_initialization_data)?;
        // The hardware runs a limited number of sessions, which opening the device counts against.
        let opened_device = device.open().map_err(|error| device_error("be opened", &error))?;

        // SAFETY: This only makes a descriptor.
        let wake_descriptor = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if wake_descriptor < 0 {
            return Err(device_error("be given a way to wake", &io::Error::last_os_error()));
        }
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                generation: 0,
                inputs: VecDeque::new(),
                inputs_in_decoder: 0,
                frames_awaiting_output: BTreeMap::new(),
                completed: VecDeque::new(),
                released_buffers: Vec::new(),
                end_of_stream: EndOfStream::NotReached,
                failure: None,
                should_stop: false,
                caller_is_waiting: false,
                decode_completed_callback: None,
            }),
            condition: Condvar::new(),
            // SAFETY: The descriptor was just made, and nothing else owns it.
            wake_descriptor: unsafe { OwnedFd::from_raw_fd(wake_descriptor) },
        });

        let mut decoder = Self {
            name: format!("V4L2 {codec_id} ({})", device.card()),
            device,
            codec_id,
            shared,
            thread: None,
            surface_budget: VideoSurfaceBudget::new(),
            converter,
            coded_size: Arc::new(Mutex::new(None)),
            bitstream_analysis: VideoBitstreamAnalysis::new(codec_id, codec_initialization_data, false)?,
            next_key: 0,
        };
        decoder.check_picture_format()?;
        let decoder_thread = DecoderThread {
            shared: decoder.shared.clone(),
            device,
            pixel_format,
            opened_device: Some(opened_device),
            coded_size: decoder.coded_size.clone(),
            session: None,
            generation: 0,
        };
        decoder.thread = Some(libmedia_rust::decoder_try_alloc!(
            std::thread::Builder::new()
                .name("V4L2Decode".to_string())
                .spawn(move || decoder_thread.run())
        ));
        Ok(Box::new(decoder))
    }

    fn check_picture_format(&self) -> DecoderErrorOr<()> {
        let format = self.converter.picture_format();
        if !format.is_8_bit_yuv420 {
            return Err(unsupported("The V4L2 decoder only decodes 8-bit 4:2:0 video"));
        }
        if let Some((width, height)) = format.size {
            if !self.device.decodes_size(self.codec_id, width, height) {
                return Err(DecoderError::format(
                    DecoderErrorCategory::NotImplemented,
                    format_args!("The V4L2 decoder does not decode video of {width}x{height}"),
                ));
            }
            *self.coded_size.lock().unwrap() = Some((width, height));
        }
        Ok(())
    }
}

impl Drop for V4L2VideoDecoder {
    fn drop(&mut self) {
        let completed;
        {
            let mut state = self.shared.lock();
            state.should_stop = true;
            completed = std::mem::take(&mut state.completed);
        }
        self.shared.wake_decoder_thread();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        drop(completed);
        // Frames that finished while the thread stopped refer to the state that holds them.
        let completed = std::mem::take(&mut self.shared.lock().completed);
        drop(completed);
    }
}

impl VideoDecoder for V4L2VideoDecoder {
    fn set_storage_freed_callback(&mut self, callback: Option<StorageFreedCallback>) {
        self.surface_budget.set_storage_freed_callback(callback);
    }

    fn set_decode_completed_callback(&mut self, callback: Option<DecodeCompletedCallback>) {
        self.shared.lock().decode_completed_callback = callback;
    }

    fn has_any_decode_in_progress(&self) -> bool {
        self.shared.lock().has_any_decode_in_progress()
    }

    fn receive_coded_data(&mut self, coded_frame: &CodedFrame, intent: DecodeIntent) -> DecoderErrorOr<()> {
        let analyzed_frame = self.bitstream_analysis.analyze(coded_frame)?;
        self.receive_analyzed_coded_data(coded_frame, &analyzed_frame.bitstream_metadata, intent)
    }

    fn receive_analyzed_coded_data(
        &mut self,
        coded_frame: &CodedFrame,
        bitstream_metadata: &VideoBitstreamMetadata,
        intent: DecodeIntent,
    ) -> DecoderErrorOr<()> {
        // Each spatial layer is a shown frame, and only the last is meant to be displayed. The firmware does not tell which
        // of the frames it puts out for one coded frame is which.
        if self.codec_id == CodecID::VP9 && vp9::shown_frame_count(coded_frame.data()) > 1 {
            return Err(unsupported("The V4L2 decoder does not decode VP9 with spatial layers"));
        }
        let data = self.converter.convert(coded_frame)?;
        self.check_picture_format()?;
        if data.is_empty() {
            return Ok(());
        }
        let information = FrameInformation {
            timestamp: coded_frame.presentation_timestamp(),
            duration: coded_frame.duration(),
            intent,
            high_dynamic_range_metadata: bitstream_metadata.high_dynamic_range_metadata,
            cicp: self.converter.picture_format().cicp,
        };

        {
            let mut state = self.shared.lock();
            if state.end_of_stream != EndOfStream::NotReached {
                return Err(DecoderError::with_description(
                    DecoderErrorCategory::EndOfStream,
                    "The decoder has been told that the stream ended",
                ));
            }
            // The caller has to take finished frames for the decoder to go on, so this does not wait when there are any.
            state.caller_is_waiting = true;
            let mut state = self
                .shared
                .condition
                .wait_while(state, |state| {
                    state.inputs.len() >= MAXIMUM_WAITING_INPUT_COUNT
                        && state.completed.is_empty()
                        && state.failure.is_none()
                })
                .unwrap();
            state.caller_is_waiting = false;
            if let Some(failure) = &state.failure {
                return Err(failure.clone());
            }

            let key = self.next_key;
            self.next_key = key.wrapping_add(1);
            let first_key_to_keep = key.saturating_sub(MAXIMUM_FRAMES_AWAITING_OUTPUT);
            state.frames_awaiting_output = state.frames_awaiting_output.split_off(&first_key_to_keep);
            state.frames_awaiting_output.insert(key, information);
            state.inputs.push_back(Input { key, data });
        }
        self.shared.wake_decoder_thread();
        Ok(())
    }

    fn signal_end_of_stream(&mut self) {
        {
            let mut state = self.shared.lock();
            if state.end_of_stream == EndOfStream::NotReached {
                state.end_of_stream = EndOfStream::Requested;
            }
        }
        self.shared.wake_decoder_thread();
    }

    fn take_next_output(
        &mut self,
        container_color_metadata: &ColorMetadata,
        _target: Option<Duration>,
    ) -> DecoderErrorOr<Arc<VideoFrame>> {
        let output = {
            let mut state = self.shared.lock();
            loop {
                if let Some(output) = state.completed.pop_front() {
                    break output;
                }
                if let Some(failure) = &state.failure {
                    return Err(failure.clone());
                }
                match state.end_of_stream {
                    EndOfStream::NotReached => {
                        return Err(DecoderError::with_description(
                            DecoderErrorCategory::NeedsMoreInput,
                            "The decoder has no finished frame to hand out",
                        ));
                    }
                    EndOfStream::Reached => {
                        return Err(DecoderError::with_description(
                            DecoderErrorCategory::EndOfStream,
                            "The decoder has been drained",
                        ));
                    }
                    EndOfStream::Requested => {}
                }
                state.caller_is_waiting = true;
                state = self.shared.condition.wait(state).unwrap();
                state.caller_is_waiting = false;
            }
        };

        let Some(storage) = self
            .surface_budget
            .try_hold(output.surface.clone(), output.contents.clone())
        else {
            self.shared.lock().completed.push_front(output);
            return Err(DecoderError::with_description(
                DecoderErrorCategory::TryAgain,
                "Every video surface the decoder may hand out is held elsewhere",
            ));
        };

        let information = output.information;
        let mut color_metadata = *container_color_metadata;
        color_metadata.adopt_specified_values(&information.high_dynamic_range_metadata);
        color_metadata.cicp.adopt_specified_values(information.cicp);
        Ok(Arc::new(VideoFrame::new(
            information.timestamp,
            information.duration,
            output.size,
            8,
            Subsampling::yuv420(),
            color_metadata,
            storage,
            None,
        )))
    }

    fn flush(&mut self) {
        self.bitstream_analysis.forget_stream();
        self.converter.restart();
        let completed;
        {
            let mut state = self.shared.lock();
            state.generation = state.generation.wrapping_add(1);
            state.inputs.clear();
            state.inputs_in_decoder = 0;
            state.frames_awaiting_output.clear();
            state.end_of_stream = EndOfStream::NotReached;
            state.failure = None;
            completed = std::mem::take(&mut state.completed);
        }
        drop(completed);
        self.shared.wake_decoder_thread();
    }

    fn name(&self) -> String {
        self.name.clone()
    }
}

#[cfg(all(test, cpp_media_libraries))]
mod tests;
