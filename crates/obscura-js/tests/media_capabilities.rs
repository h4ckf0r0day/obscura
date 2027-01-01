use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::json;

#[tokio::test(flavor = "current_thread")]
async fn rejects_invalid_media_configurations_and_reports_unavailable_codecs() {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    let source = r#"(async () => {
        const api = navigator.mediaCapabilities;
        const tracks = {contentType:'audio/x-unavailable'};
        const video = {contentType:'video/x-unavailable', width:32, height:32, bitrate:8000, framerate:30};
        async function inspect(method, cfg) {
            const promise = api[method](cfg);
            try {
                const info = await promise;
                return [info.supported, info.smooth, info.powerEfficient,
                        info.keySystemAccess === null, info.configuration !== cfg];
            } catch (e) { return e.name; }
        }
        return [
            Object.prototype.toString.call(api),
            api === navigator.mediaCapabilities,
            await inspect('decodingInfo', undefined),
            await inspect('encodingInfo', {type:'webrtc'}),
            await inspect('decodingInfo', {type:'file',video:{...video,framerate:0}}),
            await inspect('decodingInfo', {type:'file',video:{...video,contentType:'audio/mpeg'}}),
            await inspect('decodingInfo', {type:'file',audio:{contentType:'audio/webm; charset=utf-8'}}),
            await inspect('decodingInfo', {type:'file',audio:tracks,video}),
            await inspect('encodingInfo', {type:'webrtc',audio:tracks})
        ];
    })()"#;
    let result = runtime
        .evaluate_for_cdp(source, true, true)
        .await
        .unwrap()
        .value
        .unwrap();
    assert_eq!(
        result,
        json!([
            "[object MediaCapabilities]",
            true,
            "TypeError",
            "TypeError",
            "TypeError",
            "TypeError",
            "TypeError",
            [false, false, false, true, true],
            [false, false, false, false, true]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn audio_factory_and_media_element_attributes_dispatch_state_changes() {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    let source = r#"(async () => {
        const audio = new Audio('data:audio/x-unavailable,');
        const video = document.createElement('video');
        const events = [];
        const listen = e => events.push([e.type, e.bubbles, e.target === video]);
        video.addEventListener('volumechange', listen);
        video.addEventListener('ratechange', listen);
        const error = fn => { try { fn(); return null; } catch (e) { return e.name; } };
        const errors = [
            error(() => Audio()),
            error(() => video.canPlayType()),
            error(() => video.volume = 1.25),
            error(() => video.volume = NaN),
            error(() => video.playbackRate = -1),
            error(() => video.currentTime = Infinity)
        ];
        video.volume = 0.25;
        video.volume = 0.25;
        video.defaultMuted = true;
        const beforeMute = [video.muted, video.hasAttribute('muted')];
        video.muted = true;
        video.defaultMuted = false;
        video.playbackRate = 2;
        video.currentTime = 1.5;
        video.controls = true;
        video.loop = true;
        video.playsInline = true;
        video.crossOrigin = 'USE-CREDENTIALS';
        const immediately = events.length;
        await new Promise(resolve => setTimeout(resolve, 30));
        return [
            audio instanceof HTMLAudioElement, audio instanceof HTMLMediaElement,
            document.createElement('audio') instanceof Audio, audio.ownerDocument === document,
            audio.paused, Number.isNaN(audio.duration), audio.preload,
            audio.getAttribute('src'), video.preload, video.crossOrigin,
            video.hasAttribute('controls'), video.hasAttribute('loop'), video.hasAttribute('playsinline'),
            video.volume, video.muted, video.defaultMuted, video.currentTime, video.playbackRate,
            beforeMute, immediately, events, errors
        ];
    })()"#;
    let result = runtime
        .evaluate_for_cdp(source, true, true)
        .await
        .unwrap()
        .value
        .unwrap();
    assert_eq!(
        result,
        json!([
            true,
            true,
            true,
            true,
            true,
            true,
            "auto",
            "data:audio/x-unavailable,",
            "metadata",
            "use-credentials",
            true,
            true,
            true,
            0.25,
            true,
            false,
            1.5,
            2,
            [false, true],
            0,
            [
                ["volumechange", false, true],
                ["volumechange", false, true],
                ["ratechange", false, true]
            ],
            [
                "TypeError",
                "TypeError",
                "IndexSizeError",
                "TypeError",
                "NotSupportedError",
                "TypeError"
            ]
        ])
    );
}
