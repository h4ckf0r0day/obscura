#![cfg(feature = "video")]

use obscura_render::video::{VideoError, WebmVideo};

const VP9_CLIP: &[u8] = include_bytes!("clip.webm");
const FIRST_VP9_PACKET_OFFSET: usize = 488;
const INPUT_LIMIT: usize = 32 * 1024 * 1024;

#[test]
fn decodes_webm_frames_and_preserves_presentation_times() {
    let mut video = WebmVideo::open(VP9_CLIP.to_vec()).unwrap();
    let mut frames = Vec::new();
    while let Some(frame) = video.next_frame().unwrap() {
        frames.push(frame);
    }

    assert_eq!(frames.len(), 10);
    assert_eq!((frames[0].width, frames[0].height), (64, 48));
    assert_eq!(frames[0].yuv.each_ref().map(Vec::len), [3072, 768, 768]);
    assert_eq!(frames[0].time, 0.0);
    assert!((frames[9].time - 1.8).abs() < 0.000_001);
    assert!(frames.windows(2).all(|pair| pair[0].time < pair[1].time));
    assert_ne!(frames[0].yuv, frames[9].yuv);
}

#[test]
fn rejects_invalid_container_data() {
    let result = WebmVideo::open(b"not a WebM file".to_vec()).map(drop);
    assert!(matches!(result, Err(VideoError::Container(_))), "{result:?}");
}

#[test]
fn reports_a_decoder_error_for_a_corrupted_vp9_packet() {
    let mut clip = VP9_CLIP.to_vec();
    let header = &mut clip[FIRST_VP9_PACKET_OFFSET..][..4];
    assert_eq!(header, &[0x82, 0x49, 0x83, 0x42]);
    header[0] = 0;

    let mut video = WebmVideo::open(clip).expect("container and track must still be valid");
    let result = video.next_frame().map(|frame| frame.is_some());
    assert!(matches!(result, Err(VideoError::Decoder(_))), "{result:?}");
}

#[test]
fn rejects_webm_input_one_byte_over_the_limit() {
    let mut clip = VP9_CLIP.to_vec();
    clip.resize(INPUT_LIMIT, 0);
    WebmVideo::open(clip.clone()).expect("a clip at the input limit must open");

    clip.push(0);
    let result = WebmVideo::open(clip).map(drop);
    assert!(matches!(result, Err(VideoError::InputSize)), "{result:?}");
}

#[test]
fn reports_no_supported_track_for_valid_vp8_webm() {
    let result = WebmVideo::open(include_bytes!("vp8.webm").to_vec()).map(drop);
    assert!(matches!(result, Err(VideoError::NoVideoTrack)), "{result:?}");
}

#[cfg(feature = "audio")]
#[test]
fn decodes_opus_on_the_webm_timeline_and_trims_codec_padding() {
    use obscura_render::video::MediaFrame;

    let mut media = WebmVideo::open(include_bytes!("sync.webm").to_vec()).unwrap();
    let mut video_times = Vec::new();
    let mut audio_start = None;
    let mut audio_end = 0.0;
    let mut samples = 0;
    let mut peak = 0.0_f32;
    while let Some(frame) = media.next_media_frame().unwrap() {
        match frame {
            MediaFrame::Video(frame) => video_times.push(frame.time),
            MediaFrame::Audio(frame) => {
                assert_eq!(frame.channels, 1);
                let start = *audio_start.get_or_insert(frame.time);
                if samples != 0 {
                    assert!((frame.time - audio_end).abs() <= 0.0011);
                }
                assert!(frame.time >= start);
                audio_end = frame.time + frame.samples.len() as f64 / 48_000.0;
                samples += frame.samples.len();
                for sample in frame.samples {
                    assert!(sample.is_finite() && sample.abs() <= 1.0);
                    peak = peak.max(sample.abs());
                }
            }
        }
    }
    assert_eq!(samples, 96_000);
    assert!(peak > 0.05, "decoded PCM must contain the reference tone");
    assert_eq!(video_times.len(), 10);
    assert!((audio_start.unwrap() - video_times[0]).abs() <= 0.001);
    assert!((audio_end - 2.0).abs() <= 0.001);
}

#[cfg(feature = "mp4")]
#[test]
fn decodes_h264_and_aac_from_mp4() {
    use obscura_render::video::{mp4::Mp4Video, MediaFrame};
    use std::io::Cursor;

    let mut video = Mp4Video::open(Box::new(Cursor::new(include_bytes!("clip.mp4"))), false).unwrap();
    let mut times = Vec::new();
    let mut peak = 0.0_f32;
    while let Some(frame) = video.next_media_frame().unwrap() {
        match frame {
            MediaFrame::Video(frame) => {
                assert_eq!((frame.width, frame.height), (64, 48));
                times.push(frame.time);
            }
            MediaFrame::Audio(frame) => {
                assert_eq!(frame.channels, 1);
                assert_eq!(frame.sample_rate, 48_000);
                peak = frame.samples.iter().fold(peak, |peak, sample| peak.max(sample.abs()));
            }
        }
    }
    assert_eq!(times.len(), 10, "{times:?}");
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]), "{times:?}");
    assert!(peak > 0.05);
}
