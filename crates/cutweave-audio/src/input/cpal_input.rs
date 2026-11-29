// SPDX-License-Identifier: GPL-3.0-or-later
//! The cpal capture backend (WASAPI on Windows, CoreAudio on macOS): device lookup, format
//! negotiation, and the stream whose data callback fills the [`CaptureSink`].
//!
//! * **Rate.** The device's own: a recording is written at the rate the device captures at, so
//!   nothing is resampled on the way in (the mixer resamples a take whose rate differs from the
//!   sequence's, as it does for any imported file).
//! * **Channels.** The device's own, capped at [`MAX_RECORD_CHANNELS`](super::MAX_RECORD_CHANNELS):
//!   a device with more is recorded from its first channels, which is where a microphone is.
//! * **Format.** The device's default sample format, converted to `f32` in the callback (every
//!   format cpal has is convertible).
//! * **Permission.** cpal reports a microphone the operating system refuses as
//!   `ErrorKind::PermissionDenied`, which becomes [`InputError::PermissionDenied`] and, further
//!   up, the `permission_denied` command error the editor explains. macOS asks the person the
//!   first time a stream opens (the app needs `NSMicrophoneUsageDescription`); Windows refuses
//!   outright while its microphone privacy switch is off.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, SampleFormat, StreamConfig, SupportedBufferSize};
use cutweave_model::SampleRate;

use super::{
    CaptureSink, DeviceInfo, InputBackend, InputDevice, InputError, InputErrors, InputFault,
    InputInfo, InputRequest, LiveInput, MAX_RECORD_CHANNELS,
};

/// The cpal host of this platform, for capture.
pub(crate) struct CpalInput {
    host: cpal::Host,
}

impl CpalInput {
    pub(crate) fn new() -> CpalInput {
        CpalInput {
            host: cpal::default_host(),
        }
    }
}

fn backend_error(context: &str, e: &cpal::Error) -> InputError {
    match e.kind() {
        ErrorKind::PermissionDenied => InputError::PermissionDenied(e.to_string()),
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => InputError::NoDevice,
        ErrorKind::UnsupportedConfig => InputError::Unsupported(format!("{context}: {e}")),
        _ => InputError::Backend(format!("{context}: {e}")),
    }
}

/// The device's display name (never panics, unlike `Display` on a vanished device).
fn device_name(d: &cpal::Device) -> String {
    d.description()
        .map_or_else(|_| "unknown device".to_owned(), |x| x.name().to_owned())
}

fn device_id(d: &cpal::Device) -> Option<String> {
    d.id().ok().map(|id| id.to_string())
}

fn find_device(host: &cpal::Host, device: &InputDevice) -> Result<cpal::Device, InputError> {
    match device {
        InputDevice::Default | InputDevice::Null => {
            host.default_input_device().ok_or(InputError::NoDevice)
        }
        InputDevice::Named(needle) => {
            let lower = needle.to_lowercase();
            host.input_devices()
                .map_err(|e| backend_error("listing input devices", &e))?
                .find(|d| {
                    device_name(d).to_lowercase().contains(&lower)
                        || device_id(d).as_deref() == Some(needle.as_str())
                })
                .ok_or_else(|| InputError::DeviceNotFound(needle.clone()))
        }
    }
}

/// Lists the input devices of the default host.
pub(crate) fn input_devices() -> Result<Vec<DeviceInfo>, InputError> {
    let host = cpal::default_host();
    let default = host.default_input_device().as_ref().and_then(device_id);
    let devices = host
        .input_devices()
        .map_err(|e| backend_error("listing input devices", &e))?;
    Ok(devices
        .map(|d| {
            let id = device_id(&d).unwrap_or_default();
            let config = d.default_input_config().ok();
            DeviceInfo {
                is_default: default.as_deref() == Some(id.as_str()),
                name: device_name(&d),
                id,
                default_rate: config
                    .as_ref()
                    .map(cpal::SupportedStreamConfig::sample_rate),
                channels: config.as_ref().map(cpal::SupportedStreamConfig::channels),
                sample_format: config.as_ref().map(|c| format!("{:?}", c.sample_format())),
                buffer_range: config.as_ref().and_then(|c| match c.buffer_size() {
                    SupportedBufferSize::Range { min, max } => Some((*min, *max)),
                    SupportedBufferSize::Unknown => None,
                }),
            }
        })
        .collect())
}

/// A sample a device hands in, as `f32` in `[-1, 1]`.
pub(crate) trait InputSample: cpal::SizedSample {
    fn to_f32(self) -> f32;
}

macro_rules! cpal_input_samples {
    ($($t:ty),* $(,)?) => {$(
        impl InputSample for $t {
            #[inline]
            fn to_f32(self) -> f32 {
                <f32 as cpal::FromSample<$t>>::from_sample_(self)
            }
        }
    )*};
}

cpal_input_samples!(
    f32,
    f64,
    i8,
    i16,
    cpal::I24,
    i32,
    i64,
    u8,
    u16,
    cpal::U24,
    u32,
    u64
);

struct CpalCapture {
    stream: cpal::Stream,
    info: InputInfo,
}

impl LiveInput for CpalCapture {
    fn info(&self) -> InputInfo {
        self.info.clone()
    }
}

impl Drop for CpalCapture {
    fn drop(&mut self) {
        // Dropping the stream stops it and joins its thread, which drops the capture sink.
        let _ = self.stream.pause();
    }
}

fn fault_of(e: &cpal::Error) -> InputFault {
    match e.kind() {
        ErrorKind::Xrun => InputFault::Xrun,
        ErrorKind::RealtimeDenied => InputFault::Warning(e.to_string()),
        // Everything else ends the take: a rerouted or invalidated capture stream would change
        // the rate and the latency in the middle of a file.
        _ => InputFault::Fatal(e.to_string()),
    }
}

/// Opens a stream that converts `T` to `f32` and hands whole callbacks to `sink`. `keep` is how
/// many of the device's channels go into the file (its first ones).
fn build<T: InputSample>(
    device: &cpal::Device,
    config: StreamConfig,
    mut sink: CaptureSink,
    keep: u16,
    errors: InputErrors,
) -> Result<cpal::Stream, cpal::Error> {
    let device_channels = usize::from(config.channels.max(1));
    let keep = usize::from(keep.max(1)).min(device_channels);
    // The callback must not allocate, so the buffer the samples are converted into is made
    // here, with room for four times the frames per callback that were asked for. A callback
    // larger than that is handed over in several pieces rather than growing it.
    let per_callback = match config.buffer_size {
        BufferSize::Fixed(frames) => usize::try_from(frames).unwrap_or(1024),
        BufferSize::Default => 4096,
    };
    let capacity_frames = per_callback.clamp(1024, 1 << 16) * 4;
    let mut taken: Vec<f32> = vec![0.0; capacity_frames * keep];
    device.build_input_stream::<T, _, _>(
        config,
        move |data: &[T], info: &cpal::InputCallbackInfo| {
            let ts = info.timestamp();
            let latency = ts.callback.saturating_duration_since(ts.capture);
            let latency_ns = u64::try_from(latency.as_nanos()).unwrap_or(u64::MAX);
            let mut done = 0;
            let frames = data.len() / device_channels;
            while done < frames {
                let batch = (frames - done).min(capacity_frames);
                for frame in 0..batch {
                    let from = (done + frame) * device_channels;
                    for channel in 0..keep {
                        taken[frame * keep + channel] = data[from + channel].to_f32();
                    }
                }
                sink.capture(&taken[..batch * keep], keep, latency_ns);
                done += batch;
            }
        },
        move |e: cpal::Error| errors.report(fault_of(&e)),
        None,
    )
}

/// The frames per callback to ask for, clamped to the device's range.
fn buffer_for(requested: Option<u32>, range: SupportedBufferSize) -> Option<u32> {
    let frames = requested?;
    Some(match range {
        SupportedBufferSize::Range { min, max } if min <= max => frames.clamp(min, max),
        _ => frames,
    })
}

impl InputBackend for CpalInput {
    fn open(
        &mut self,
        request: &InputRequest,
        sink: CaptureSink,
        errors: InputErrors,
    ) -> Result<Box<dyn LiveInput>, InputError> {
        let device = find_device(&self.host, &request.device)?;
        let default = device
            .default_input_config()
            .map_err(|e| backend_error("default input config", &e))?;
        let rate = SampleRate::new(default.sample_rate()).map_err(|_| {
            InputError::Unsupported(format!("device rate {} Hz", default.sample_rate()))
        })?;
        let keep = request
            .channels
            .clamp(1, MAX_RECORD_CHANNELS)
            .min(default.channels().max(1));
        let config = StreamConfig {
            channels: default.channels(),
            sample_rate: default.sample_rate(),
            buffer_size: buffer_for(request.buffer_frames, *default.buffer_size())
                .map_or(BufferSize::Default, BufferSize::Fixed),
        };
        let format = default.sample_format();
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, sink, keep, errors),
            SampleFormat::F64 => build::<f64>(&device, config, sink, keep, errors),
            SampleFormat::I8 => build::<i8>(&device, config, sink, keep, errors),
            SampleFormat::I16 => build::<i16>(&device, config, sink, keep, errors),
            SampleFormat::I24 => build::<cpal::I24>(&device, config, sink, keep, errors),
            SampleFormat::I32 => build::<i32>(&device, config, sink, keep, errors),
            SampleFormat::I64 => build::<i64>(&device, config, sink, keep, errors),
            SampleFormat::U8 => build::<u8>(&device, config, sink, keep, errors),
            SampleFormat::U16 => build::<u16>(&device, config, sink, keep, errors),
            SampleFormat::U24 => build::<cpal::U24>(&device, config, sink, keep, errors),
            SampleFormat::U32 => build::<u32>(&device, config, sink, keep, errors),
            SampleFormat::U64 => build::<u64>(&device, config, sink, keep, errors),
            other => {
                drop(sink);
                return Err(InputError::Unsupported(format!(
                    "sample format {other:?}"
                )));
            }
        }
        .map_err(|e| backend_error("opening the input stream", &e))?;
        stream
            .play()
            .map_err(|e| backend_error("starting the input stream", &e))?;
        let info = InputInfo {
            host: self.host.id().name().to_owned(),
            device: device_name(&device),
            rate,
            channels: keep,
            sample_format: format!("{format:?}"),
            period_frames: stream.buffer_size().ok(),
        };
        tracing::info!(
            host = %info.host,
            device = %info.device,
            rate = info.rate.hz(),
            channels = info.channels,
            device_channels = default.channels(),
            format = %info.sample_format,
            period = ?info.period_frames,
            "audio input stream started"
        );
        Ok(Box::new(CpalCapture { stream, info }))
    }
}
