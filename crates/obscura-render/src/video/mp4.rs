use std::collections::VecDeque;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::Mutex;

use openh264::decoder::{Decoder, DecoderConfig, Flush};
use openh264::formats::YUVSource;
use openh264::OpenH264API;
use symphonia::core::codecs::audio::{well_known::CODEC_ID_AAC, AudioDecoder};
use symphonia::core::codecs::video::well_known::{
    extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, CODEC_ID_H264,
};
use symphonia::core::formats::{probe::Hint, FormatReader};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::units::TimeBase;

use super::{AudioFrame, MediaFrame, ReadSeek, VideoError, VideoFrame, MAX_DIMENSION, MAX_PACKET_BYTES};

pub struct Mp4Video {
    format: Box<dyn FormatReader>,
    video: VideoTrack,
    audio: Option<AudioTrack>,
    duration: Option<f64>,
    remaining: VecDeque<VideoFrame>,
    ended: bool,
}

struct VideoTrack {
    id: u32,
    base: TimeBase,
    length_width: usize,
    decoder: Decoder,
    timestamps: Vec<f64>,
}

struct AudioTrack {
    id: u32,
    base: TimeBase,
    decoder: AacDecoder,
}

enum AacDecoder {
    Lc(Box<dyn AudioDecoder>),
    He(fdk_aac::dec::Decoder),
}

struct Input {
    reader: Mutex<Box<dyn ReadSeek>>,
    length: Option<u64>,
}

impl Read for Input {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.reader.get_mut().unwrap().read(bytes)
    }
}

impl Seek for Input {
    fn seek(&mut self, offset: SeekFrom) -> io::Result<u64> {
        self.reader.get_mut().unwrap().seek(offset)
    }
}

impl MediaSource for Input {
    fn is_seekable(&self) -> bool { self.length.is_some() }
    fn byte_len(&self) -> Option<u64> { self.length }
}

fn error(error: impl std::fmt::Display) -> VideoError {
    VideoError::Mp4(error.to_string())
}

fn open_format(mut reader: Box<dyn ReadSeek>, streaming: bool) -> Result<Box<dyn FormatReader>, VideoError> {
    let length = if streaming { None } else {
        let length = reader.seek(SeekFrom::End(0)).map_err(error)?;
        reader.rewind().map_err(error)?;
        Some(length)
    };
    let input = Input { reader: Mutex::new(reader), length };
    let stream = MediaSourceStream::new(Box::new(input), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("mp4");
    symphonia::default::get_probe()
        .probe(&hint, stream, Default::default(), Default::default()).map_err(error)
}

impl Mp4Video {
    pub fn open(reader: Box<dyn ReadSeek>, streaming: bool) -> Result<Self, VideoError> {
        let format = open_format(reader, streaming)?;
        let (track, params) = format.tracks().iter().find_map(|track| {
            let params = track.codec_params.as_ref()?.video()?;
            (params.codec == CODEC_ID_H264).then_some((track, params))
        }).ok_or_else(|| error("No H.264 track"))?;
        if [params.width, params.height].into_iter()
            .any(|size| !matches!(size, Some(size) if (1..=MAX_DIMENSION).contains(&usize::from(size)))) {
            return Err(VideoError::FrameLayout);
        }
        let base = track.time_base.ok_or(VideoError::InvalidPacket)?;
        let duration = track.duration.and_then(|time| base.calc_duration(time)).map(|time| time.as_secs_f64());
        let config = params.extra_data.iter().find(|data| data.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            .ok_or_else(|| error("Missing AVC decoder configuration"))?;
        let (length_width, parameter_sets) = avc_config(&config.data)?;
        let mut decoder = Decoder::with_api_config(
            OpenH264API::from_source(), DecoderConfig::new().flush_after_decode(Flush::NoFlush),
        ).map_err(error)?;
        decoder.decode(&parameter_sets).map_err(error)?;
        let video = VideoTrack { id: track.id, base, length_width, decoder, timestamps: Vec::new() };
        let audio = AudioTrack::open(&*format)?;
        Ok(Self { format, video, audio, duration, remaining: VecDeque::new(), ended: false })
    }

    pub fn duration(&self) -> Option<f64> { self.duration }

    pub fn next_media_frame(&mut self) -> Result<Option<MediaFrame>, VideoError> {
        if self.ended {
            return Ok(self.remaining.pop_front().map(MediaFrame::Video));
        }
        while let Some(packet) = self.format.next_packet().map_err(error)? {
            if packet.data.len() > MAX_PACKET_BYTES {
                return Err(VideoError::InvalidPacket);
            }
            if packet.track_id == self.video.id {
                let mut annex_b = Vec::with_capacity(packet.data.len());
                nals(&packet.data, self.video.length_width, None, &mut annex_b)?;
                insert_timestamp(&mut self.video, packet.pts)?;
                if let Some(frame) = self.video.decoder.decode(&annex_b).map_err(error)? {
                    let time = self.video.timestamps.remove(0);
                    return copy_video(&frame, time).map(|frame| Some(MediaFrame::Video(frame)));
                }
            } else if let Some(audio) = self.audio.as_mut().filter(|audio| audio.id == packet.track_id) {
                if let Some(frame) = audio.decode(&packet)? {
                    return Ok(Some(MediaFrame::Audio(frame)));
                }
            }
        }
        self.ended = true;
        for frame in self.video.decoder.flush_remaining().map_err(error)? {
            if self.video.timestamps.is_empty() { return Err(VideoError::InvalidPacket); }
            self.remaining.push_back(copy_video(&frame, self.video.timestamps.remove(0))?);
        }
        Ok(self.remaining.pop_front().map(MediaFrame::Video))
    }
}

impl AudioTrack {
    fn open(format: &dyn FormatReader) -> Result<Option<Self>, VideoError> {
        format.tracks().iter().find_map(|track| {
            let params = track.codec_params.as_ref()?.audio()?;
            (params.codec == CODEC_ID_AAC).then_some((track, params))
        }).map(|(track, params)| {
            let base = track.time_base.ok_or(VideoError::InvalidPacket)?;
            let codecs = symphonia::default::get_codecs();
            let decoder = match codecs.make_audio_decoder(params, &Default::default()) {
                Ok(decoder) => AacDecoder::Lc(decoder),
                Err(symphonia::core::errors::Error::Unsupported(_)) => {
                    let Some(extra) = params.extra_data.as_deref().filter(|extra| !extra.is_empty()) else {
                        return Err(error("HE-AAC configuration is missing"));
                    };
                    AacDecoder::He(he_aac(extra)?)
                }
                Err(decode_error) => return Err(error(decode_error)),
            };
            Ok(Some(AudioTrack { id: track.id, base, decoder }))
        }).transpose().map(Option::flatten)
    }

    fn decode(&mut self, packet: &symphonia::core::packet::Packet) -> Result<Option<AudioFrame>, VideoError> {
        let time = self.base.calc_time(packet.pts).ok_or(VideoError::InvalidPacket)?.as_secs_f64();
        match &mut self.decoder {
            AacDecoder::Lc(decoder) => {
                let decoded = decoder.decode(packet).map_err(error)?;
                let channels = decoded.spec().channels().count();
                if !(1..=2).contains(&channels) {
                    return Err(error("Only mono and stereo AAC are supported"));
                }
                let mut samples = vec![0.0; decoded.samples_interleaved()];
                decoded.copy_to_slice_interleaved(&mut samples);
                Ok(Some(AudioFrame { time, channels, sample_rate: decoded.spec().rate(), samples }))
            }
            AacDecoder::He(decoder) => decode_he_aac(decoder, &packet.data, time),
        }
    }
}

fn he_aac(extra: &[u8]) -> Result<fdk_aac::dec::Decoder, VideoError> {
    let mut decoder = fdk_aac::dec::Decoder::new(fdk_aac::dec::Transport::Raw);
    decoder.config_raw(extra).map_err(error)?;
    let _ = decoder.set_max_output_channels(2);
    Ok(decoder)
}

fn decode_he_aac(decoder: &mut fdk_aac::dec::Decoder, packet: &[u8], time: f64) -> Result<Option<AudioFrame>, VideoError> {
    let mut rest = packet;
    while !rest.is_empty() {
        let used = decoder.fill(rest).map_err(error)?;
        if used == 0 {
            return Err(error("HE-AAC frame was not consumed"));
        }
        rest = &rest[used..];
    }
    let mut pcm = [0i16; 2048 * 8];
    if let Err(failure) = decoder.decode_frame(&mut pcm) {
        return if failure == fdk_aac::dec::DecoderError::NOT_ENOUGH_BITS { Ok(None) } else { Err(error(failure)) };
    }
    let info = decoder.stream_info();
    let channels = info.numChannels as usize;
    let frame = info.frameSize as usize;
    if channels == 0 || frame == 0 {
        return Ok(None);
    }
    if channels > 2 {
        return Err(error("HE-AAC has more than two channels"));
    }
    let samples = pcm[..channels * frame].iter().map(|sample| f32::from(*sample) / 32768.0).collect();
    Ok(Some(AudioFrame { time, channels, sample_rate: info.sampleRate as u32, samples }))
}

pub struct Mp4Audio {
    format: Box<dyn FormatReader>,
    track: AudioTrack,
}

impl Mp4Audio {
    pub fn open(reader: Box<dyn ReadSeek>, streaming: bool) -> Result<Self, VideoError> {
        let format = open_format(reader, streaming)?;
        let track = AudioTrack::open(&*format)?.ok_or_else(|| error("No AAC track"))?;
        Ok(Self { format, track })
    }

    pub fn next_frame(&mut self) -> Result<Option<AudioFrame>, VideoError> {
        while let Some(packet) = self.format.next_packet().map_err(error)? {
            if packet.track_id == self.track.id {
                if packet.data.len() > MAX_PACKET_BYTES { return Err(VideoError::InvalidPacket); }
                if let Some(frame) = self.track.decode(&packet)? {
                    return Ok(Some(frame));
                }
            }
        }
        Ok(None)
    }
}

fn insert_timestamp(track: &mut VideoTrack, pts: symphonia::core::units::Timestamp) -> Result<(), VideoError> {
    if track.timestamps.len() >= 32 { return Err(VideoError::InvalidPacket); }
    let time = track.base.calc_time(pts).ok_or(VideoError::InvalidPacket)?.as_secs_f64();
    let index = track.timestamps.partition_point(|existing| *existing <= time);
    track.timestamps.insert(index, time);
    Ok(())
}

fn avc_config(bytes: &[u8]) -> Result<(usize, Vec<u8>), VideoError> {
    let &[1, _, _, _, length, sps, ref rest @ ..] = bytes else {
        return Err(VideoError::InvalidPacket);
    };
    let width = usize::from(length & 3) + 1;
    let mut parameter_sets = Vec::with_capacity(bytes.len());
    let rest = nals(rest, 2, Some(usize::from(sps & 31)), &mut parameter_sets)?;
    let (&pps, rest) = rest.split_first().ok_or(VideoError::InvalidPacket)?;
    nals(rest, 2, Some(usize::from(pps)), &mut parameter_sets)?;
    Ok((width, parameter_sets))
}

fn nals<'a>(mut bytes: &'a [u8], width: usize, count: Option<usize>, output: &mut Vec<u8>) -> Result<&'a [u8], VideoError> {
    let mut seen = 0;
    while count.map_or(!bytes.is_empty(), |count| seen < count) {
        let (length, rest) = bytes.split_at_checked(width).ok_or(VideoError::InvalidPacket)?;
        let size = length.iter().fold(0usize, |size, byte| (size << 8) | usize::from(*byte));
        let (nal, rest) = rest.split_at_checked(size).ok_or(VideoError::InvalidPacket)?;
        if nal.is_empty() || output.len() + size + 4 > MAX_PACKET_BYTES {
            return Err(VideoError::InvalidPacket);
        }
        output.extend_from_slice(&[0, 0, 0, 1]);
        output.extend_from_slice(nal);
        bytes = rest;
        seen += 1;
    }
    Ok(bytes)
}

fn copy_video(frame: &impl YUVSource, time: f64) -> Result<VideoFrame, VideoError> {
    let (width, height) = frame.dimensions();
    if !(1..=MAX_DIMENSION).contains(&width) || !(1..=MAX_DIMENSION).contains(&height) {
        return Err(VideoError::FrameLayout);
    }
    let (y, u, v) = frame.strides();
    let plane = |source: &[u8], stride: usize, width: usize, height: usize| {
        if stride < width || source.len() < stride.saturating_mul(height) {
            return Err(VideoError::FrameLayout);
        }
        Ok(source.chunks_exact(stride).take(height).flat_map(|row| row[..width].iter().copied()).collect())
    };
    let cw = width.div_ceil(2);
    let ch = height.div_ceil(2);
    Ok(VideoFrame { time, width, height, yuv: [
        plane(frame.y(), y, width, height)?, plane(frame.u(), u, cw, ch)?, plane(frame.v(), v, cw, ch)?,
    ] })
}

