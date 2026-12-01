#[cfg(feature = "audio-output")]
mod output;
#[cfg(feature = "media-source")]
mod stream;

use super::{frame_state, NodeId};
use deno_core::{op2, OpState};
use deno_error::JsErrorBox;
use obscura_render::video::{MediaFrame, ReadSeek, VideoFrame, WebmVideo};
use std::cell::RefCell;
use std::io::Cursor;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::{mpsc, Mutex, Semaphore};

type FrameResult = Result<Vec<u8>, JsErrorBox>;

static WORKERS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(16)));

static NEXT_DECODER: AtomicU32 = AtomicU32::new(1);

pub(super) struct VideoDecoder {
    id: u32,
    #[cfg(feature = "audio-output")]
    audio: Option<Arc<output::AudioOutput>>,
    frames: Rc<Mutex<mpsc::Receiver<FrameResult>>>,
    #[cfg(feature = "media-source")]
    stream: Option<stream::Input>,
}

#[op2(fast)]
pub(super) fn op_video_open(
    state: &OpState,
    nid: u32,
    frame_id: u32,
    #[buffer] bytes: &[u8],
    #[buffer] audio_bytes: &[u8],
    target: f64,
) -> Result<u32, JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if bytes.len().saturating_add(audio_bytes.len()) > obscura_render::video::MAX_INPUT_BYTES {
            return Err(JsErrorBox::range_error("Video input is too large"));
        }
        if !audio_bytes.is_empty() && !cfg!(feature = "audio") {
            return Err(JsErrorBox::type_error("Separate audio is unavailable"));
        }
        let audio = (!audio_bytes.is_empty()).then(|| Box::new(Cursor::new(audio_bytes.to_vec())) as Box<dyn ReadSeek>);
        start_decoder(state, nid, frame_id, Box::new(Cursor::new(bytes.to_vec())), audio, target,
            #[cfg(feature = "media-source")]
            None,
        )
    })).unwrap_or_else(|_| Err(JsErrorBox::generic("Video open panicked")))
}

#[cfg(feature = "media-source")]
#[op2(fast)]
pub(super) fn op_video_stream_open(
    state: &OpState,
    nid: u32,
    frame_id: u32,
    audio: bool,
    target: f64,
) -> Result<u32, JsErrorBox> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if audio && !cfg!(feature = "audio") {
            return Err(JsErrorBox::type_error("Separate audio is unavailable"));
        }
        let input = stream::Input::new(audio);
        let (video, audio) = input.readers();
        let audio = audio.map(|reader| Box::new(reader) as Box<dyn ReadSeek>);
        start_decoder(state, nid, frame_id, Box::new(video), audio, target, Some(input))
    })).unwrap_or_else(|_| Err(JsErrorBox::generic("Video stream open panicked")))
}

#[cfg(feature = "media-source")]
#[op2(fast)]
pub(super) fn op_video_stream_append(
    state: &OpState,
    nid: u32,
    frame_id: u32,
    id: u32,
    audio: bool,
    finished: bool,
    #[buffer] bytes: &[u8],
) -> bool {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let shared = frame_state(state, frame_id);
        let mut state = shared.borrow_mut();
        let Some(input) = state.video_decoders.get_mut(&NodeId::new(nid))
            .filter(|decoder| decoder.id == id)
            .and_then(|decoder| decoder.stream.as_mut()) else {
            return false;
        };
        if finished {
            input.finish();
            return true;
        }
        input.append(audio, bytes)
    })).unwrap_or(false)
}

fn start_decoder(
    state: &OpState,
    nid: u32,
    frame_id: u32,
    reader: Box<dyn ReadSeek>,
    audio_reader: Option<Box<dyn ReadSeek>>,
    target: f64,
    #[cfg(feature = "media-source")] stream: Option<stream::Input>,
) -> Result<u32, JsErrorBox> {
    let shared = frame_state(state, frame_id);
    let mut state = shared.borrow_mut();
    let node = NodeId::new(nid);
    if !is_video(&state, node) {
        return Err(JsErrorBox::type_error("Video element unavailable"));
    }
    #[cfg(not(feature = "audio"))]
    let _ = audio_reader;
    let permit = WORKERS.clone().try_acquire_owned()
        .map_err(|_| JsErrorBox::generic("No video decoder slot available"))?;
    let (sender, receiver) = mpsc::channel(1);
    #[cfg(feature = "audio-output")]
    let audio = output::AudioOutput::requested();
    #[cfg(feature = "audio-output")]
    let worker_audio = audio.clone();
    #[cfg(feature = "media-source")]
    let streaming = stream.is_some();
    #[cfg(not(feature = "media-source"))]
    let streaming = false;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        if let Err(error) = decode(reader, &sender, target, streaming,
            #[cfg(feature = "audio")]
            audio_reader,
            #[cfg(feature = "audio-output")]
            worker_audio.as_deref(),
        ) {
            tokio::runtime::Handle::current().spawn(async move {
                let _ = sender.send(Err(error)).await;
            });
        }
    });
    let id = NEXT_DECODER.fetch_add(1, Ordering::Relaxed);
    state.video_decoders.insert(node, VideoDecoder {
        id,
        #[cfg(feature = "audio-output")]
        audio,
        frames: Rc::new(Mutex::new(receiver)),
        #[cfg(feature = "media-source")]
        stream,
    });
    Ok(id)
}

#[op2]
#[buffer]
pub(super) async fn op_video_next(
    state: Rc<RefCell<OpState>>,
    nid: u32,
    frame_id: u32,
    id: u32,
) -> Result<Vec<u8>, JsErrorBox> {
    let shared = frame_state(&state.borrow(), frame_id);
    let frames = shared.borrow().video_decoders.get(&NodeId::new(nid))
        .filter(|decoder| decoder.id == id)
        .map(|decoder| decoder.frames.clone())
        .ok_or_else(|| JsErrorBox::generic("Video decoder closed"))?;
    let mut receiver = frames.lock().await;
    receiver.recv().await.unwrap_or_else(|| Ok(Vec::new()))
}

#[op2(fast)]
pub(super) fn op_video_close(state: &OpState, nid: u32, frame_id: u32, id: u32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let shared = frame_state(state, frame_id);
        let mut state = shared.borrow_mut();
        let node = NodeId::new(nid);
        if state.video_decoders.get(&node).is_some_and(|decoder| decoder.id == id) {
            state.video_decoders.remove(&node);
        }
    }));
}

fn is_video(state: &super::ObscuraState, node: NodeId) -> bool {
    state.dom.as_ref().and_then(|dom| dom.get_node(node))
        .is_some_and(|node| node.as_element().is_some_and(|name| name.local.as_ref() == "video"))
}

#[op2(fast)]
pub(super) fn op_video_clear(state: &OpState, nid: u32, frame_id: u32) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let shared = frame_state(state, frame_id);
        let mut state = shared.borrow_mut();
        let node = NodeId::new(nid);
        if is_video(&state, node) && state.canvas_surfaces.remove(&node).is_some() {
            state.activity_generation = state.activity_generation.wrapping_add(1);
        }
    }));
}

#[cfg(feature = "audio")]
#[op2(fast)]
pub(super) fn op_video_has_audio() -> bool { true }

#[cfg(feature = "audio-output")]
#[op2(fast)]
pub(super) fn op_video_audio_control(
    state: &OpState,
    nid: u32,
    frame_id: u32,
    id: u32,
    playing: bool,
    time: f64,
    gain: f32,
) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let shared = frame_state(state, frame_id);
        let state = shared.borrow();
        if let Some(audio) = state.video_decoders.get(&NodeId::new(nid))
            .filter(|decoder| decoder.id == id)
            .and_then(|decoder| decoder.audio.as_ref())
        {
            audio.control(playing, time, gain);
        }
    }));
}

enum MediaDecoder {
    Webm(WebmVideo),
    #[cfg(feature = "mp4")]
    Mp4(obscura_render::video::mp4::Mp4Video),
}

impl MediaDecoder {
    fn open(reader: Box<dyn ReadSeek>, streaming: bool) -> Result<Self, obscura_render::video::VideoError> {
        #[cfg(feature = "mp4")]
        {
            let mut reader = reader;
            {
                let mut header = [0; 8];
                let is_mp4 = reader.read_exact(&mut header).is_ok() && &header[4..] == b"ftyp";
                reader.rewind().map_err(|error| obscura_render::video::VideoError::Mp4(error.to_string()))?;
                if is_mp4 {
                    return obscura_render::video::mp4::Mp4Video::open(reader, streaming).map(Self::Mp4);
                }
            }
            return WebmVideo::from_reader(reader).map(Self::Webm);
        }
        #[cfg(not(feature = "mp4"))]
        {
            let _ = streaming;
            WebmVideo::from_reader(reader).map(Self::Webm)
        }
    }

    fn duration(&self) -> Option<f64> {
        match self {
            Self::Webm(video) => video.duration(),
            #[cfg(feature = "mp4")]
            Self::Mp4(video) => video.duration(),
        }
    }

    fn next_frame(&mut self) -> Result<Option<MediaFrame>, obscura_render::video::VideoError> {
        match self {
            Self::Webm(video) => video.next_media_frame(),
            #[cfg(feature = "mp4")]
            Self::Mp4(video) => video.next_media_frame(),
        }
    }
}

#[cfg(feature = "audio")]
enum SeparateAudio {
    Webm(obscura_render::video::WebmAudio),
    #[cfg(feature = "mp4")]
    Mp4(obscura_render::video::mp4::Mp4Audio),
}

#[cfg(feature = "audio")]
impl SeparateAudio {
    fn open(reader: Box<dyn ReadSeek>, video: &MediaDecoder, _streaming: bool) -> Result<Self, obscura_render::video::VideoError> {
        match video {
            MediaDecoder::Webm(_) => obscura_render::video::WebmAudio::from_reader(reader).map(Self::Webm),
            #[cfg(feature = "mp4")]
            MediaDecoder::Mp4(_) => obscura_render::video::mp4::Mp4Audio::open(reader, _streaming).map(Self::Mp4),
        }
    }

    fn next_frame(&mut self) -> Result<Option<obscura_render::video::AudioFrame>, obscura_render::video::VideoError> {
        match self {
            Self::Webm(audio) => audio.next_frame(),
            #[cfg(feature = "mp4")]
            Self::Mp4(audio) => audio.next_frame(),
        }
    }
}

#[cfg(feature = "mp4")]
#[op2(fast)]
pub(super) fn op_video_has_mp4() -> bool { true }

fn decode(
    reader: Box<dyn ReadSeek>,
    sender: &mpsc::Sender<FrameResult>,
    target: f64,
    streaming: bool,
    #[cfg(feature = "audio")] audio_reader: Option<Box<dyn ReadSeek>>,
    #[cfg(feature = "audio-output")] mut audio: Option<&output::AudioOutput>,
) -> Result<(), JsErrorBox> {
    let error = |error: obscura_render::video::VideoError| JsErrorBox::generic(error.to_string());
    let mut video = MediaDecoder::open(reader, streaming).map_err(error)?;
    #[cfg(feature = "audio")]
    let split_tracks = audio_reader.is_some();
    #[cfg(feature = "audio")]
    let mut separate_audio = audio_reader.map(|reader| SeparateAudio::open(reader, &video, streaming))
        .transpose().map_err(error)?;
    #[cfg(feature = "audio")]
    let mut audio_frame = None;
    let duration = video.duration().unwrap_or(f64::NAN);
    #[cfg(feature = "audio-output")]
    let mut audio_open = false;
    #[cfg(feature = "audio-output")]
    let mut push_audio = |frame: obscura_render::video::AudioFrame| {
        if frame.time < target - 0.12 {
            return;
        }
        if let Some(sink) = audio {
            if !audio_open {
                if let Err(error) = sink.open() {
                    tracing::warn!(%error, "audio output unavailable");
                    audio = None;
                    return;
                }
                audio_open = true;
            }
            sink.push(frame);
        }
    };
    #[cfg(all(feature = "audio", not(feature = "audio-output")))]
    let mut push_audio = |_| {};
    #[cfg(feature = "audio")]
    let mut advance_audio = |time: f64,
        push_audio: &mut dyn FnMut(obscura_render::video::AudioFrame)| -> Result<(), JsErrorBox> {
        if let Some(track) = separate_audio.as_mut() {
            while !sender.is_closed() {
                let Some(frame) = audio_frame.take().map_or_else(|| match track.next_frame() {
                    Err(ref failure) if streaming && failure.is_unexpected_eof() => Ok(None),
                    result => result,
                }, |frame| Ok(Some(frame)))
                    .map_err(error)? else {
                    separate_audio = None;
                    break;
                };
                if frame.time > time {
                    audio_frame = Some(frame);
                    break;
                }
                push_audio(frame);
            }
        }
        Ok(())
    };
    let mut presented = false;
    let mut preceding_frame = None;
    while !sender.is_closed() {
        let next = match video.next_frame() {
            Err(ref failure) if streaming && presented && failure.is_unexpected_eof() => None,
            result => result.map_err(error)?,
        };
        match next {
            Some(MediaFrame::Video(frame)) => {
                #[cfg(feature = "audio")]
                advance_audio(frame.time, &mut push_audio)?;
                if frame.time < target {
                    if !presented {
                        preceding_frame = Some(frame);
                    }
                    continue;
                }
                preceding_frame = None;
                presented = true;
                if sender.blocking_send(Ok(pixels(frame, duration))).is_err() {
                    break;
                }
            }
            #[cfg(feature = "audio")]
            Some(MediaFrame::Audio(_frame)) => {
                #[cfg(feature = "audio-output")]
                if !split_tracks {
                    push_audio(_frame);
                }
            }
            None => {
                if let Some(mut frame) = preceding_frame.take() {
                    frame.time = target;
                    if sender.blocking_send(Ok(pixels(frame, duration))).is_err() {
                        break;
                    }
                }
                #[cfg(feature = "audio")]
                if duration.is_finite() {
                    advance_audio(duration, &mut push_audio)?;
                }
                break;
            }
        }
    }
    Ok(())
}

fn pixels(frame: VideoFrame, duration: f64) -> Vec<u8> {
    let mut output = vec![0u8; 24 + frame.width * frame.height * 4];
    output[0..8].copy_from_slice(&frame.time.to_le_bytes());
    output[8..12].copy_from_slice(&(frame.width as u32).to_le_bytes());
    output[12..16].copy_from_slice(&(frame.height as u32).to_le_bytes());
    output[16..24].copy_from_slice(&duration.to_le_bytes());
    let chroma_width = frame.width.div_ceil(2);
    let y_plane = &frame.yuv[0];
    let u_plane = &frame.yuv[1];
    let v_plane = &frame.yuv[2];
    let rgba = &mut output[24..];
    for (row, dst_row) in rgba.chunks_exact_mut(frame.width * 4).enumerate() {
        let y_row = &y_plane[row * frame.width..(row + 1) * frame.width];
        let c_row = (row >> 1) * chroma_width;
        let u_row = &u_plane[c_row..c_row + chroma_width];
        let v_row = &v_plane[c_row..c_row + chroma_width];
        for (column, pixel) in dst_row.chunks_exact_mut(4).enumerate() {
            let y = (i32::from(y_row[column]) - 16) * 298;
            let u = i32::from(u_row[column >> 1]) - 128;
            let v = i32::from(v_row[column >> 1]) - 128;
            pixel[0] = ((y + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            pixel[1] = ((y - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            pixel[2] = ((y + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            pixel[3] = 255;
        }
    }
    output
}

#[cfg(feature = "media-source")]
#[op2(fast)]
pub(super) fn op_media_source_limit() -> u32 {
    obscura_render::video::MAX_INPUT_BYTES as u32
}
