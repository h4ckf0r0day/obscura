#[cfg(feature = "mp4")]
pub mod mp4;

#[cfg(feature = "audio")]
mod audio;

#[cfg(feature = "audio")]
pub use audio::AudioFrame;
#[cfg(feature = "audio")]
pub use audio::SAMPLE_RATE as AUDIO_SAMPLE_RATE;

use std::io::Cursor;
use std::mem::MaybeUninit;
use std::{ptr, slice};

use oxideav_core::{CodecRegistry, Demuxer};
pub use oxideav_core::ReadSeek;
use oxideav_mkv::demux::{open_typed, MkvDemuxer};
use thiserror::Error;
use vpx_sys::{
    vpx_codec_ctx_t, vpx_codec_dec_init_ver, vpx_codec_decode,
    vpx_codec_destroy, vpx_codec_err_t, vpx_codec_get_frame, vpx_codec_iter_t,
    vpx_codec_vp9_dx, vpx_image_t, vpx_img_fmt_t, VPX_DECODER_ABI_VERSION,
};

const MAX_DIMENSION: usize = 4096;
pub const MAX_INPUT_BYTES: usize = 32 * 1024 * 1024;
const MAX_PACKET_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum VideoError {
    #[cfg(feature = "mp4")]
    #[error("MP4: {0}")]
    Mp4(String),
    #[error("WebM input exceeds the supported size")]
    InputSize,
    #[error("input is not a WebM container")]
    Format,
    #[error("WebM contains no VP9 video track")]
    NoVideoTrack,
    #[error("WebM packet has an invalid size or presentation timestamp")]
    InvalidPacket,
    #[error("unsupported VP9 frame layout")]
    FrameLayout,
    #[error("libvpx error: {0:?}")]
    Decoder(vpx_codec_err_t),
    #[cfg(feature = "audio")]
    #[error("invalid or unsupported Opus track")]
    AudioFormat,
    #[cfg(feature = "audio")]
    #[error("Opus decode failed: {0}")]
    AudioDecode(#[from] opus::Error),
    #[error(transparent)]
    Container(#[from] oxideav_core::Error),
}

impl VideoError {
    pub fn is_unexpected_eof(&self) -> bool {
        matches!(self, Self::Container(oxideav_core::Error::Io(error))
            if error.kind() == std::io::ErrorKind::UnexpectedEof)
    }
}

pub struct VideoFrame {
    pub time: f64,
    pub width: usize,
    pub height: usize,
    pub yuv: [Vec<u8>; 3],
}

pub enum MediaFrame {
    Video(VideoFrame),
    #[cfg(feature = "audio")]
    Audio(AudioFrame),
}

pub struct WebmVideo {
    demuxer: MkvDemuxer,
    track: u32,
    #[cfg(feature = "audio")]
    audio: Option<audio::OpusTrack>,
    decoder: Decoder,
    time: f64,
    iterator: vpx_codec_iter_t,
    pending: bool,
}

impl WebmVideo {
    pub fn open(bytes: Vec<u8>) -> Result<Self, VideoError> {
        if bytes.len() > MAX_INPUT_BYTES {
            return Err(VideoError::InputSize);
        }
        Self::from_reader(Box::new(Cursor::new(bytes)))
    }

    pub fn from_reader(reader: Box<dyn ReadSeek>) -> Result<Self, VideoError> {
        let demuxer = open_webm(reader)?;
        let track = demuxer
            .streams()
            .iter()
            .find(|stream| stream.params.codec_id.as_str() == "vp9")
            .ok_or(VideoError::NoVideoTrack)?
            .index;
        Ok(Self {
            #[cfg(feature = "audio")]
            audio: audio::OpusTrack::open(&demuxer)?,
            demuxer,
            track,
            decoder: Decoder::new()?,
            time: 0.0,
            iterator: ptr::null(),
            pending: false,
        })
    }

    pub fn duration(&self) -> Option<f64> {
        self.demuxer.duration_micros().map(|micros| micros as f64 / 1_000_000.0)
    }

    pub fn next_frame(&mut self) -> Result<Option<VideoFrame>, VideoError> {
        loop {
            match self.next_media_frame()? {
                Some(MediaFrame::Video(frame)) => return Ok(Some(frame)),
                #[cfg(feature = "audio")]
                Some(MediaFrame::Audio(_)) => {}
                None => return Ok(None),
            }
        }
    }

    pub fn next_media_frame(&mut self) -> Result<Option<MediaFrame>, VideoError> {
        loop {
            if self.pending {
                let image = unsafe {
                    vpx_codec_get_frame(&mut self.decoder.0, &mut self.iterator).as_ref()
                };
                if let Some(image) = image {
                    return copy_frame(image, self.time).map(|frame| Some(MediaFrame::Video(frame)));
                }
                self.pending = false;
            }
            let packet = match self.demuxer.next_packet() {
                Ok(packet) => packet,
                Err(oxideav_core::Error::Eof) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            if packet.stream_index != self.track {
                #[cfg(feature = "audio")]
                if let Some(audio) = self.audio.as_mut().filter(|audio| audio.index == packet.stream_index) {
                    let padding = self.demuxer.block_group_meta()
                        .and_then(|meta| meta.discard_padding()).unwrap_or(0);
                    if let Some(frame) = audio.decode(packet, padding)? {
                        return Ok(Some(MediaFrame::Audio(frame)));
                    }
                }
                continue;
            }
            self.time = packet
                .pts
                .filter(|_| packet.time_base.is_valid())
                .map(|pts| packet.time_base.seconds_of(pts))
                .filter(|time| time.is_finite())
                .ok_or(VideoError::InvalidPacket)?;
            self.decoder.decode(&packet.data)?;
            self.iterator = ptr::null();
            self.pending = true;
        }
    }
}

fn open_webm(reader: Box<dyn ReadSeek>) -> Result<MkvDemuxer, VideoError> {
    let demuxer = open_typed(reader, &CodecRegistry::new())?;
    if demuxer.ebml_header().doc_type != "webm" {
        return Err(VideoError::Format);
    }
    Ok(demuxer)
}

#[cfg(feature = "audio")]
pub use audio::WebmAudio;

struct Decoder(vpx_codec_ctx_t);

impl Decoder {
    fn new() -> Result<Self, VideoError> {
        let mut context = MaybeUninit::<vpx_codec_ctx_t>::zeroed();
        let result = unsafe {
            vpx_codec_dec_init_ver(
                context.as_mut_ptr(),
                vpx_codec_vp9_dx(),
                ptr::null(),
                0,
                VPX_DECODER_ABI_VERSION as i32,
            )
        };
        check_decoder(result)?;
        Ok(Self(unsafe { context.assume_init() }))
    }

    fn decode(&mut self, bytes: &[u8]) -> Result<(), VideoError> {
        if !(1..=MAX_PACKET_BYTES).contains(&bytes.len()) {
            return Err(VideoError::InvalidPacket);
        }
        check_decoder(unsafe {
            vpx_codec_decode(
                &mut self.0,
                bytes.as_ptr(),
                bytes.len() as u32,
                ptr::null_mut(),
                0,
            )
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        unsafe { vpx_codec_destroy(&mut self.0) };
    }
}

fn check_decoder(result: vpx_codec_err_t) -> Result<(), VideoError> {
    match result {
        vpx_codec_err_t::VPX_CODEC_OK => Ok(()),
        error => Err(VideoError::Decoder(error)),
    }
}

fn copy_frame(image: &vpx_image_t, time: f64) -> Result<VideoFrame, VideoError> {
    let width = image.d_w as usize;
    let height = image.d_h as usize;
    if image.fmt != vpx_img_fmt_t::VPX_IMG_FMT_I420
        || image.bit_depth != 8
        || !(1..=MAX_DIMENSION).contains(&width)
        || !(1..=MAX_DIMENSION).contains(&height)
    {
        return Err(VideoError::FrameLayout);
    }
    let chroma_width = width.div_ceil(2);
    let chroma_height = height.div_ceil(2);
    Ok(VideoFrame {
        time,
        width,
        height,
        yuv: [
            copy_plane(image, 0, width, height)?,
            copy_plane(image, 1, chroma_width, chroma_height)?,
            copy_plane(image, 2, chroma_width, chroma_height)?,
        ],
    })
}

fn copy_plane(
    image: &vpx_image_t,
    index: usize,
    width: usize,
    height: usize,
) -> Result<Vec<u8>, VideoError> {
    let stride = usize::try_from(image.stride[index]).map_err(|_| VideoError::FrameLayout)?;
    let plane = image.planes[index];
    if plane.is_null() || !(width..=MAX_DIMENSION * 2).contains(&stride) {
        return Err(VideoError::FrameLayout);
    }
    let mut pixels = Vec::with_capacity(width * height);
    for row in 0..height {
        let pixels_in_row = unsafe { slice::from_raw_parts(plane.add(row * stride), width) };
        pixels.extend_from_slice(pixels_in_row);
    }
    Ok(pixels)
}
