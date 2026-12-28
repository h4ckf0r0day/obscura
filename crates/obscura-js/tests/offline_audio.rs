use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::{json, Value};

async fn evaluate(source: &str) -> Value {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime
        .evaluate_for_cdp(source, true, true)
        .await
        .unwrap()
        .value
        .unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn scheduled_buffers_gain_looping_and_sine_render_real_samples() {
    let result = evaluate(r#"(async () => {
        const rate = 8000;
        const context = new OfflineAudioContext({numberOfChannels: 2, length: 8, sampleRate: rate});
        const src = context.createBufferSource();
        const buf = context.createBuffer(1, 5, rate);
        buf.copyToChannel(new Float32Array([0, 1, -1, 0.5, 1]), 0);
        src.buffer = buf;
        const gain = context.createGain();
        gain.gain.value = 0.5;
        gain.gain.setValueAtTime(0.25, 4 / rate);
        src.connect(gain);
        src.connect(gain);
        gain.connect(context.destination);
        src.start(2 / rate, 1 / rate);
        src.stop(5 / rate);
        const state = context.state;
        let complete;
        context.oncomplete = e => { complete = e.renderedBuffer; };
        const rendered = await context.startRendering();
        const values = (b, ch) => Array.from(b.getChannelData(ch), v => Math.round(v * 10000) / 10000);
        let repeated = '';
        try { await context.startRendering(); } catch (e) { repeated = e.name; }
        const stereo = new OfflineAudioContext(1, 6, rate);
        const s = stereo.createBufferSource();
        s.buffer = stereo.createBuffer(2, 2, rate);
        s.buffer.getChannelData(0).set([1, 0]);
        s.buffer.getChannelData(1).set([0, -0.5]);
        s.loop = true;
        s.connect(stereo.destination);
        s.start(0, 0, 4 / rate);
        const mixed = await stereo.startRendering();
        const wave = new OfflineAudioContext(1, 8, rate);
        const osc = wave.createOscillator();
        osc.frequency.value = rate / 8;
        osc.connect(wave.destination);
        osc.start();
        osc.stop(0.00075);
        const sine = await wave.startRendering();
        return [state, context.state, rendered.sampleRate, rendered.numberOfChannels,
                complete === rendered, repeated, values(rendered, 0), values(rendered, 1),
                values(mixed, 0), values(sine, 0)];
    })()"#).await;
    assert_eq!(
        result,
        json!([
            "suspended",
            "closed",
            8000,
            2,
            true,
            "InvalidStateError",
            [0, 0, 0.5, -0.5, 0.125, 0, 0, 0],
            [0, 0, 0.5, -0.5, 0.125, 0, 0, 0],
            [0.5, -0.25, 0.5, -0.25, 0, 0],
            [0, 0.7071, 1, 0.7071, 0, -0.7071, 0, 0]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn fanout_gain_automation_and_silence_cross_render_quanta() {
    let result = evaluate(r#"(async () => {
        const rate = 8000;
        const c = new OfflineAudioContext(1, 260, rate);
        const s = c.createBufferSource();
        s.buffer = c.createBuffer(1, 260, rate);
        s.buffer.getChannelData(0).fill(1);
        const left = c.createGain(), right = c.createGain();
        left.gain.setValueAtTime(0, 0).linearRampToValueAtTime(1, 256 / rate);
        right.gain.value = -0.25;
        s.connect(left).connect(c.destination);
        s.connect(right).connect(c.destination);
        const detached = c.createGain();
        s.connect(detached).connect(c.destination);
        detached.disconnect();
        s.start();
        const invalid = fn => { try { fn(); return 'no error'; } catch (e) { return e.name; } };
        const errors = [
            invalid(() => new OfflineAudioContext(0, 1, rate)),
            invalid(() => c.createBuffer(1, 0, rate)),
            invalid(() => s.buffer.getChannelData(1)),
            invalid(() => s.start()),
            invalid(() => c.createBufferSource().stop()),
            invalid(() => c.createBufferSource().start(-1)),
            invalid(() => s.connect(new OfflineAudioContext(1, 1, rate).destination))
        ];
        const out = (await c.startRendering()).getChannelData(0);
        const empty = new OfflineAudioContext(1, 5000, rate);
        const silent = await empty.startRendering();
        return [errors, [0, 64, 128, 192, 256, 259].map(i => out[i]), silent.getChannelData(0).every(x => x === 0)];
    })()"#).await;
    assert_eq!(
        result,
        json!([
            [
                "NotSupportedError",
                "NotSupportedError",
                "IndexSizeError",
                "InvalidStateError",
                "InvalidStateError",
                "RangeError",
                "InvalidAccessError"
            ],
            [-0.25, 0, 0.25, 0.5, 0.75, 0.75],
            true
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn offline_context_validates_buffers_and_dispatches_completion_in_order() {
    let result = evaluate(
        r#"(async () => {
        const context = new OfflineAudioContext(2, 9, 16000);
        const src = context.createBufferSource();
        let error;
        try { src.buffer = {numberOfChannels: 4294967295}; } catch (e) { error = e.name; }
        const dest = context.destination;
        for (const key of ['sampleRate', 'length', 'destination', 'currentTime', 'state']) {
            Reflect.set(context, key, 42);
        }
        let order = [];
        context.addEventListener('complete', e => order.push(e.target === context), {once:true});
        context.oncomplete = e => order.push(e.renderedBuffer.length);
        const output = await context.startRendering();
        await new Promise(resolve => setTimeout(resolve, 0));
        const copy = new Float32Array(4).fill(7);
        output.copyToChannel(new Float32Array([1, -1, 5]), 0, 7);
        output.copyFromChannel(copy, 0, 7);
        return [error, context.length, context.sampleRate, context.destination === dest,
                context.state, order, Array.from(copy)];
    })()"#,
    )
    .await;
    assert_eq!(
        result,
        json!([
            "TypeError",
            9,
            16000,
            true,
            "closed",
            [true, 9],
            [1, -1, 7, 7]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn offline_node_constructors_and_factories_use_the_same_graph() {
    let result = evaluate(
        r#"(async () => {
        const context = new OfflineAudioContext(1, 6, 8000);
        const buffer = new AudioBuffer({length: 2, sampleRate: 8000});
        buffer.getChannelData(0).set([0.5, -1]);
        const src = new AudioBufferSourceNode(context, {buffer, loop:true});
        const muted = new AudioBufferSourceNode(context, {buffer});
        muted.buffer = null;
        muted.connect(context.destination);
        muted.start();
        const gain = new GainNode(context, {gain:0.25});
        src.connect(gain).connect(context.destination);
        src.start();
        const output = await context.startRendering();
        return [context.createBufferSource() instanceof AudioBufferSourceNode,
                context.createGain() instanceof GainNode, gain.gain.defaultValue,
                Array.from(output.getChannelData(0))];
    })()"#,
    )
    .await;
    assert_eq!(
        result,
        json!([true, true, 1, [0.125, -0.25, 0.125, -0.25, 0.125, -0.25]])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn offline_channel_ports_preserve_discrete_and_speaker_routing() {
    let result = evaluate(r#"(async () => {
        const rate = 8000;
        const c = new OfflineAudioContext(4, 2, rate);
        const b = c.createBuffer(2, 2, rate);
        b.getChannelData(0).set([1, -1]);
        b.getChannelData(1).set([0.5, 0]);
        const source = new AudioBufferSourceNode(c, {buffer:b});
        const split = c.createChannelSplitter(3);
        const merge = new ChannelMergerNode(c, {numberOfInputs:4});
        const gain = new GainNode(c, {gain:0.25});
        source.connect(split);
        split.connect(merge, 1, 0);
        split.connect(merge, 1, 0);
        split.connect(merge, 0, 3);
        split.disconnect(merge, 0, 3);
        split.connect(gain, 0, 0).connect(merge, 0, 1);
        source.connect(merge, 0, 2);
        split.connect(merge, 2, 3);
        merge.connect(c.destination);
        source.start();
        const err = fn => {try {fn();return null;} catch(e){return e.name;}};
        const errors = [
            err(() => c.createChannelSplitter(0)),
            err(() => c.createChannelMerger(33)),
            err(() => split.connect(merge, 3, 0)),
            err(() => split.disconnect(merge, 0, 3)),
            err(() => merge.connect(c.destination, 0, 1))
        ];
        const output = await c.startRendering();
        const planes = buf => Array.from({length:buf.numberOfChannels}, (_, ch) => Array.from(buf.getChannelData(ch)));
        const routes = [];
        for (const n of [1, 2, 4, 6]) {
            const context = new OfflineAudioContext(n, 1, rate);
            const node = context.createBufferSource();
            node.buffer = context.createBuffer(1, 1, rate);
            node.buffer.getChannelData(0)[0] = 1;
            node.connect(context.destination);
            node.start();
            routes.push(planes(await context.startRendering()).flat());
        }
        return [planes(output), errors, routes, split.channelCount, split.numberOfOutputs,
                split.channelInterpretation, merge.channelCount, merge.numberOfInputs, merge.channelCountMode];
    })()"#).await;
    assert_eq!(
        result,
        json!([
            [[0.5, 0], [0.25, -0.25], [0.75, -0.5], [0, 0]],
            [
                "IndexSizeError",
                "IndexSizeError",
                "IndexSizeError",
                "InvalidAccessError",
                "IndexSizeError"
            ],
            [[1], [1, 1], [1, 1, 0, 0], [0, 0, 1, 0, 0, 0]],
            3,
            3,
            "discrete",
            1,
            4,
            "explicit"
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn pcm_decoding_transfers_input_and_validates_copy_views() {
    let result = evaluate(r#"(async () => {
        function pcm16(rate = 8000) {
            const bytes = new Uint8Array(60);
            const v = new DataView(bytes.buffer);
            function id(offset, word) { for (let i = 0; i < 4; i++) bytes[offset+i]=word.charCodeAt(i); }
            id(0, 'RIFF'); v.setUint32(4,52,true); id(8,'WAVE');
            id(12,'JUNK'); v.setUint32(16,0,true);
            id(20,'fmt '); v.setUint32(24,16,true);
            v.setUint16(28,1,true); v.setUint16(30,2,true); v.setUint32(32,rate,true);
            v.setUint32(36,rate*4,true); v.setUint16(40,4,true); v.setUint16(42,16,true);
            id(44,'data'); v.setUint32(48,8,true);
            [16384, -8192, -32768, 0].forEach((sample,i)=>v.setInt16(52+i*2,sample,true));
            return bytes.buffer;
        }
        const c = new OfflineAudioContext(1, 1, 8000);
        const input = pcm16(), log = [];
        let callback;
        const promise = c.decodeAudioData(input, buffer => {callback=buffer; log.push('ok');});
        log.push(input.byteLength);
        const b = await promise;
        log.push(callback===b);
        for (const bad of [input, new ArrayBuffer(0), new Uint8Array([1,2,3]).buffer, null]) {
            let p;
            try { p=c.decodeAudioData(bad, null, err=>log.push('callback:'+err.name)); }
            catch(e) {log.push('sync:'+e.name); continue;}
            try { await p; log.push('accepted'); } catch(e) {log.push('rejected:'+e.name);}
        }
        const errors = [];
        if (typeof SharedArrayBuffer !== 'undefined') {
          const shared = new Float32Array(new SharedArrayBuffer(16));
          for (const fn of ['copyToChannel','copyFromChannel']) {
            try { b[fn](shared,0); errors.push('accepted'); } catch(e) { errors.push(e.name); }
          }
        }
        const lengths = [];
        for (const rate of [1, 2999, 3000, 11025, 44000, 768001]) {
            try { lengths.push((await c.decodeAudioData(pcm16(rate))).length); }
            catch (e) { lengths.push(e.name); }
        }
        return [b.numberOfChannels,b.length,b.sampleRate,Array.from(b.getChannelData(0)),
                Array.from(b.getChannelData(1)),log, errors, lengths];
    })()"#).await;
    assert_eq!(
        result,
        json!([
            2,
            2,
            8000,
            [0.5000152587890625, -1],
            [-0.25, 0],
            [
                0,
                "ok",
                true,
                "callback:DataCloneError",
                "rejected:DataCloneError",
                "callback:EncodingError",
                "rejected:EncodingError",
                "callback:EncodingError",
                "rejected:EncodingError",
                "rejected:TypeError"
            ],
            ["TypeError", "TypeError"],
            ["EncodingError", "EncodingError", 5, 1, 0, "EncodingError"]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn audio_buffer_options_and_channel_copies_use_internal_values() {
    let result = evaluate(
        r#"(async () => {
        const keys = [];
        const b = new AudioBuffer({
            get length() { keys.push('length'); return 3; },
            get numberOfChannels() { keys.push('channels'); return 1; },
            get sampleRate() { keys.push('rate'); return 8000; }
        });
        const src = new Float32Array([0,1,2,3]).subarray(1);
        const dst = new Float32Array(4);
        src.subarray = () => new Float32Array([9,9]);
        dst.set = () => dst.fill(9);
        b.copyToChannel(src, 0);
        b.copyFromChannel(dst, 0, 1);
        return [keys, Array.from(b.getChannelData(0)), Array.from(dst)];
    })()"#,
    )
    .await;
    assert_eq!(
        result,
        json!([["length", "channels", "rate"], [1, 2, 3], [2, 3, 0, 0]])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn shared_audio_parameters_validate_and_render_ramps() {
    let result = evaluate(r#"(async () => {
        const rate = 8000;
        const context = new OfflineAudioContext(1, 8, rate);
        const gain = context.createGain();
        const param = gain.gain;
        const err = fn => {try{fn();return null;} catch(e){return e.name;}};
        const errors = [err(()=>new AudioParam()),err(()=>param.value=NaN),err(()=>param.setValueAtTime(0,-1)),err(()=>param.exponentialRampToValueAtTime(0,2))];
        const src = context.createBufferSource();
        src.buffer = context.createBuffer(1, 8, rate);
        src.buffer.getChannelData(0).fill(1);
        src.connect(gain).connect(context.destination);
        const r = param.setValueAtTime(1,0).exponentialRampToValueAtTime(0.0625,4/rate).linearRampToValueAtTime(0.3125,6/rate);
        src.start();
        const output = await context.startRendering();
        const realtime = new AudioContext();
        const live = realtime.createGain().gain;
        const results = [param instanceof AudioParam, r===param, live instanceof AudioParam, param.defaultValue, param.automationRate, src.playbackRate.automationRate,
          errors, Array.from(output.getChannelData(0),n=>Math.round(n*10000)/10000)];
        await realtime.close();
        return results;
    })()"#).await;
    assert_eq!(
        result,
        json!([
            true,
            true,
            true,
            1,
            "a-rate",
            "k-rate",
            ["TypeError", "TypeError", "RangeError", "RangeError"],
            [1, 0.5, 0.25, 0.125, 0.0625, 0.1875, 0.3125, 0.3125]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn automation_handles_equal_times_out_of_order_targets_and_hold() {
    let result = evaluate(r#"(async () => {
        const rate = 8000;
        const cases = [
            p => p.setValueAtTime(1,0).setValueAtTime(2,0).setValueAtTime(3,4/rate),
            p => p.setTargetAtTime(0,2/rate,1/rate).setValueAtTime(1,0),
            p => p.setValueAtTime(1,0).linearRampToValueAtTime(0,4/rate).cancelScheduledValues(3/rate),
            p => p.setValueAtTime(1,0).linearRampToValueAtTime(0,4/rate).cancelAndHoldAtTime(3/rate),
            p => { p.automationRate = 'k-rate'; p.setValueAtTime(0,0).linearRampToValueAtTime(1,4/rate); }
        ];
        const samples = [];
        for (const setup of cases) {
            const context = new OfflineAudioContext(1, 8, rate);
            const gain = context.createGain();
            const src = context.createBufferSource();
            src.buffer = context.createBuffer(1, 8, rate);
            src.buffer.getChannelData(0).fill(1);
            src.connect(gain).connect(context.destination);
            setup(gain.gain);
            src.start();
            const output = await context.startRendering();
            samples.push(Array.from(output.getChannelData(0), v => Math.round(v * 10000) / 10000));
        }
        return samples;
    })()"#).await;
    assert_eq!(
        result,
        json!([
            [2, 2, 2, 2, 3, 3, 3, 3],
            [1, 1, 1, 0.3679, 0.1353, 0.0498, 0.0183, 0.0067],
            [1, 1, 1, 1, 1, 1, 1, 1],
            [1, 0.75, 0.5, 0.25, 0.25, 0.25, 0.25, 0.25],
            [0, 0, 0, 0, 0, 0, 0, 0]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn analyser_reads_windowed_spectrum_and_mono_history_without_altering_output() {
    let result = evaluate(r#"(async()=>{
 const c=new OfflineAudioContext(2,256,8000), a=c.createAnalyser(), s=c.createBufferSource();
 a.fftSize=128; a.smoothingTimeConstant=0;
 const f=new Float32Array(64),b=new Uint8Array(64), t=new Uint8Array(130).fill(42);
 a.getFloatFrequencyData(f); const quiet=f.every(v=>v===-Infinity);
 s.buffer=c.createBuffer(2,256,8000);
 for(let i=128;i<256;i++) s.buffer.getChannelData(0)[i]=Math.sin(2*Math.PI*i/16);
 s.connect(a);a.connect(c.destination);s.start();
 const output=await c.startRendering();
 a.getFloatFrequencyData(f);a.getByteFrequencyData(b);a.getByteTimeDomainData(t);
 const errors=[];
 for(const [key,value] of [['fftSize',31],['fftSize',96],['minDecibels',0],['maxDecibels',-110],['smoothingTimeConstant',-1]]) {
 try {a[key]=value;errors.push('ok')} catch(e){errors.push(e.name)}
 }
 const f2=new Float32Array(128);a.getFloatTimeDomainData(f2);
 return [quiet,a.fftSize,a.frequencyBinCount,output.getChannelData(0)[132],f2[4],t[4],t[12],t[128],Math.round(f[8]*100),b[8],f.indexOf(Math.max(...f)),errors]
})()"#).await;
    assert_eq!(
        result,
        json!([
            true,
            128,
            64,
            1,
            0.5,
            192,
            64,
            42,
            -1958,
            255,
            8,
            [
                "IndexSizeError",
                "IndexSizeError",
                "IndexSizeError",
                "IndexSizeError",
                "IndexSizeError"
            ]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn automation_curves_copy_interpolate_validate_and_hold() {
    let result = evaluate(
        r#"(async () => {
        const rate = 8000;
        const c = new OfflineAudioContext(1, 8, rate);
        const gain = c.createGain(), p = gain.gain;
        const error = fn => { try { fn(); return null; } catch (e) { return e.name; } };
        const errors = [
            error(() => p.setValueCurveAtTime([1], 0, 1)),
            error(() => p.setValueCurveAtTime([1, NaN], 0, 1)),
            error(() => p.setValueCurveAtTime([0, 1], 0, 0))
        ];
        const curve = new Float32Array([0, 1, 0]);
        const chained = p.setValueCurveAtTime(curve, 2/rate, 4/rate) === p;
        curve.fill(3);
        errors.push(error(() => p.setValueAtTime(1, 4/rate)));
        errors.push(error(() => p.setValueCurveAtTime([1, 2], 0, 3/rate)));
        p.cancelAndHoldAtTime(5/rate);
        const src = c.createBufferSource();
        src.buffer = c.createBuffer(1, 8, rate);
        src.buffer.getChannelData(0).fill(1);
        src.connect(gain).connect(c.destination);
        src.start();
        const b = await c.startRendering();
        return [errors, chained, Array.from(b.getChannelData(0))];
    })()"#,
    )
    .await;
    assert_eq!(
        result,
        json!([
            [
                "InvalidStateError",
                "TypeError",
                "RangeError",
                "NotSupportedError",
                "NotSupportedError"
            ],
            true,
            [1, 1, 0, 0.5, 1, 0.5, 0.5, 0.5]
        ])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn offline_feedback_mutes_every_member_of_overlapping_cycles() {
    let result = evaluate(r#"(async () => {
        const c = new OfflineAudioContext(1, 8, 8000);
        const b = c.createBuffer(1, 8, 8000);
        b.getChannelData(0).fill(0.25);
        const src = new AudioBufferSourceNode(c, {buffer:b});
        const a = c.createGain(), mid = c.createGain(), last = c.createGain(), outside = c.createGain();
        src.connect(outside).connect(c.destination);
        a.connect(c.destination);
        mid.connect(a);
        a.connect(mid);
        last.connect(a);
        mid.connect(last);
        src.connect(last);
        last.connect(c.destination);
        src.start();
        return Array.from((await c.startRendering()).getChannelData(0));
    })()"#).await;
    assert_eq!(
        result,
        json!([0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25, 0.25])
    );
}

#[tokio::test(flavor = "current_thread")]
async fn analyser_connects_to_its_own_destination_and_rejects_other_contexts() {
    let result = evaluate(
        r#"(() => {
        const c = new AudioContext();
        const a = c.createAnalyser();
        a.connect(c.destination);
        const data = new Float32Array(8);
        a.getFloatFrequencyData(data);
        let error;
        try { a.connect(new AudioContext().destination); } catch (e) { error = e.name; }
        return [a.context === c, a.frequencyBinCount, data.every(v => v === -Infinity), error];
    })()"#,
    )
    .await;
    assert_eq!(result, json!([true, 1024, true, "InvalidAccessError"]));
}

#[tokio::test(flavor = "current_thread")]
async fn constant_sources_obey_scheduling_and_explicit_discrete_channels() {
    let result = evaluate(r#"(async () => {
        const c = new OfflineAudioContext(2, 8, 8000);
        const src = new ConstantSourceNode(c, {offset:0.25});
        const gain = new GainNode(c, {channelCountMode:'explicit',channelCount:2,channelInterpretation:'discrete'});
        const analyser = new AnalyserNode(c, {channelCount:3,channelCountMode:'clamped-max',channelInterpretation:'discrete'});
        src.offset.setValueAtTime(0.75,4/8000);
        src.connect(gain).connect(analyser).connect(c.destination);
        src.start(2/8000);src.stop(6/8000);
        const wave = new OscillatorNode(c, {frequency:1000});
        const err = fn => {try {fn(); return null;}catch(e){return e.name;}};
        const flags = [
            err(()=>new AnalyserNode(c,{channelCount:0})),err(()=>new GainNode(c,{channelCount:33})),
            err(()=>new AnalyserNode(c,{channelCountMode:'no'})),err(()=>new AnalyserNode(c,{channelInterpretation:'no'})),
            err(()=>new OscillatorNode(c,{type:'no'})),err(()=>new OscillatorNode(c,{type:'custom'})),err(()=>wave.type='custom')
        ];
        const samples = await c.startRendering();
        return [c.createConstantSource() instanceof ConstantSourceNode, c.createOscillator() instanceof OscillatorNode,
                src.offset.value,src.offset.defaultValue, wave.type,wave.frequency.value,
                analyser.channelCount,analyser.channelCountMode,analyser.channelInterpretation,
                Array.from(samples.getChannelData(0)),Array.from(samples.getChannelData(1)),flags];
    })()"#).await;
    assert_eq!(
        result,
        json!([
            true,
            true,
            0.75,
            1,
            "sine",
            1000,
            3,
            "clamped-max",
            "discrete",
            [0, 0, 0.25, 0.25, 0.75, 0.75, 0, 0],
            [0, 0, 0, 0, 0, 0, 0, 0],
            [
                "NotSupportedError",
                "NotSupportedError",
                "TypeError",
                "TypeError",
                "TypeError",
                "InvalidStateError",
                "InvalidStateError"
            ]
        ])
    );
}
