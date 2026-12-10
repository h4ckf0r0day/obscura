use super::{open_webm, VideoError};
use oxideav_core::{Demuxer, Packet, ReadSeek};
use oxideav_mkv::demux::MkvDemuxer;
use opus::{Channels, Decoder, SoftClip};

pub const SAMPLE_RATE: usize = 48_000;
const MAX_FRAME_SAMPLES: usize = SAMPLE_RATE * 120 / 1000;

pub struct AudioFrame {
    pub time: f64,
    pub channels: usize,
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

pub(super) struct OpusTrack {
    pub index: u32,
    channels: usize,
    delay: f64,
    pre_skip: usize,
    decoder: Decoder,
    clip: SoftClip,
}

impl OpusTrack {
    pub fn open(demuxer: &MkvDemuxer) -> Result<Option<Self>, VideoError> {
        let Some(stream) = demuxer.streams().iter().find(|stream| stream.params.codec_id.as_str() == "opus") else {
            return Ok(None);
        };
        let header = &stream.params.extradata;
        if header.len() < 19 || &header[..8] != b"OpusHead" || header[8] > 15 || header[18] != 0 {
            return Err(VideoError::AudioFormat);
        }
        let channels = match header[9] {
            1 => Channels::Mono,
            2 => Channels::Stereo,
            _ => return Err(VideoError::AudioFormat),
        };
        let pre_skip = u16::from_le_bytes([header[10], header[11]]) as usize;
        let delay = demuxer.track_codec_timing(stream.index)
            .and_then(|timing| timing.codec_delay_explicit())
            .map_or(pre_skip as f64 / SAMPLE_RATE as f64, |nanos| nanos as f64 / 1e9);
        let mut decoder = Decoder::new(SAMPLE_RATE as u32, channels)?;
        decoder.set_gain(i16::from_le_bytes([header[16], header[17]]) as i32)?;
        Ok(Some(Self {
            index: stream.index,
            channels: header[9] as usize,
            delay,
            pre_skip,
            decoder,
            clip: SoftClip::new(channels),
        }))
    }

    pub fn decode(&mut self, packet: Packet, padding: i64) -> Result<Option<AudioFrame>, VideoError> {
        if packet.data.is_empty() || !packet.time_base.is_valid() {
            return Err(VideoError::InvalidPacket);
        }
        let time = packet.pts.map(|pts| packet.time_base.seconds_of(pts) - self.delay)
            .filter(|time| time.is_finite()).ok_or(VideoError::InvalidPacket)?;
        let mut samples = vec![0.0; MAX_FRAME_SAMPLES * self.channels];
        let count = self.decoder.decode_float(&packet.data, &mut samples, false)?;
        let skip = self.pre_skip.min(count);
        self.pre_skip -= skip;
        let discard = ((padding.unsigned_abs() as u128 * SAMPLE_RATE as u128 + 500_000_000)
            / 1_000_000_000).min(count as u128) as usize;
        let start = if padding < 0 { skip.max(discard) } else { skip };
        let end = if padding > 0 { count - discard } else { count };
        if start >= end {
            return Ok(None);
        }
        samples.truncate(end * self.channels);
        samples.drain(..start * self.channels);
        self.clip.apply(&mut samples);
        Ok(Some(AudioFrame { time: time + start as f64 / SAMPLE_RATE as f64, channels: self.channels, sample_rate: SAMPLE_RATE as u32, samples }))
    }
}


pub struct WebmAudio {
    demuxer: MkvDemuxer,
    track: OpusTrack,
}

impl WebmAudio {
    pub fn from_reader(reader: Box<dyn ReadSeek>) -> Result<Self, VideoError> {
        let demuxer = open_webm(reader)?;
        let track = OpusTrack::open(&demuxer)?.ok_or(VideoError::AudioFormat)?;
        Ok(Self { demuxer, track })
    }

    pub fn next_frame(&mut self) -> Result<Option<AudioFrame>, VideoError> {
        loop {
            let packet = match self.demuxer.next_packet() {
                Ok(packet) => packet,
                Err(oxideav_core::Error::Eof) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            if packet.stream_index == self.track.index {
                let padding = self.demuxer.block_group_meta()
                    .and_then(|meta| meta.discard_padding()).unwrap_or(0);
                if let Some(frame) = self.track.decode(packet, padding)? {
                    return Ok(Some(frame));
                }
            }
        }
    }
}
