use obscura_js::runtime::ObscuraJsRuntime;
use serde_json::{json, Value};

async fn evaluate(source: &str) -> Value {
    let mut runtime = ObscuraJsRuntime::new();
    runtime.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    runtime.run_page_init();
    runtime.evaluate_for_cdp(source, true, true).await.unwrap().value.unwrap()
}

#[tokio::test(flavor = "current_thread")]
async fn text_encoder_returns_fresh_utf8_bytes_and_replaces_unpaired_surrogates() {
    let value = evaluate(r#"(async () => {
        const encoder = new TextEncoder();
        const text = "a\0\u00e9\u96ea\ud83d\ude80\ud800z\udfff";
        let calls = 0;
        const bytes = encoder.encode({ toString() { ++calls; return text; } });
        const copy = encoder.encode(text);
        copy[0] = 0;
        const response = new Response(text);
        let symbolError = false;
        try { encoder.encode(Symbol('x')); } catch (e) { symbolError = e instanceof TypeError; }
        return [calls, bytes instanceof Uint8Array, bytes.buffer !== copy.buffer,
            encoder.encode().byteLength, encoder.encode(undefined).byteLength, symbolError,
            Array.from(bytes), await response.text()];
    })()"#).await;
    assert_eq!(value, json!([
        1, true, true, 0, 0, true,
        [97, 0, 195, 169, 233, 155, 170, 240, 159, 154, 128, 239, 191, 189, 122, 239, 191, 189],
        "a\0é雪🚀�z�"
    ]));
}

#[tokio::test(flavor = "current_thread")]
async fn queuing_strategies_measure_chunks_and_require_a_high_water_mark() {
    let value = evaluate(r#"(() => {
        const bytes = new ByteLengthQueuingStrategy({highWaterMark: '16'});
        const count = new CountQueuingStrategy({highWaterMark: -1});
        const chunk = new Uint8Array(4);
        const size = bytes.size;
        function rejectsInvalidInit(Strategy) {
            for (const args of [[], [{}], [null]]) {
                try { new Strategy(...args); return false; } catch (e) { if (!(e instanceof TypeError)) return false; }
            }
            return ['highWaterMark', 'size'].every((prop) => {
                try { Object.getOwnPropertyDescriptor(Strategy.prototype, prop).get.call({}); return false; }
                catch (e) { return e instanceof TypeError; }
            });
        }
        let streamDesiredSize = null;
        new ReadableStream({ start(c) { streamDesiredSize = c.desiredSize; } }, bytes);
        return {
            marks: [bytes.highWaterMark, count.highWaterMark],
            sizes: [size(chunk), size({byteLength: 'raw'}), count.size(chunk)],
            sharedSize: size === new ByteLengthQueuingStrategy({highWaterMark: 0}).size,
            nativeSize: Function.prototype.toString.call(size).includes('[native code]'),
            tags: [Object.prototype.toString.call(bytes), Object.prototype.toString.call(count)],
            required: [ByteLengthQueuingStrategy, CountQueuingStrategy].every(rejectsInvalidInit),
            streamDesiredSize,
        };
    })()"#).await;
    assert_eq!(value, json!({
        "marks": [16, -1],
        "sizes": [4, "raw", 1],
        "sharedSize": true,
        "nativeSize": true,
        "tags": ["[object ByteLengthQueuingStrategy]", "[object CountQueuingStrategy]"],
        "required": true,
        "streamDesiredSize": 16
    }));
}

#[tokio::test(flavor = "current_thread")]
async fn response_streams_preserve_bytes_errors_and_clone_consumption() {
    let value = evaluate(r#"(async () => {
        const original = new Response('{"ok":true}');
        const json = await new Response(original.body).json();
        const binary = new Response(new ReadableStream({start(c) { c.enqueue(new Uint8Array([0,255,128])); c.close(); }}));
        const copy = binary.clone();
        const unused = [binary.bodyUsed, copy.bodyUsed];
        const a = [...new Uint8Array(await binary.arrayBuffer())];
        const b = [...new Uint8Array(await copy.arrayBuffer())];
        let badChunk = false, sourceError = false, consumed = false;
        try { await new Response(new ReadableStream({start(c) {c.enqueue('not bytes');c.close();}})).text(); } catch(e) {badChunk=e instanceof TypeError;}
        try { await new Response(new ReadableStream({start(c) {c.error(new Error('source failure'));}})).text(); } catch(e) {sourceError=e.message==='source failure';}
        try { binary.clone(); } catch(e) { consumed=e instanceof TypeError; }
        return {json,a,b,unused,badChunk,sourceError,consumed};
    })()"#).await;
    assert_eq!(value, json!({"json":{"ok":true},"a":[0,255,128],"b":[0,255,128],"unused":[false,false],"badChunk":true,"sourceError":true,"consumed":true}));
}

#[tokio::test(flavor = "current_thread")]
async fn response_streams_keep_demand_and_cancellation_with_the_source() {
    let value = evaluate(r#"(async () => {
        let pulls=0, cancelled=null;
        const source=new ReadableStream({pull(c){pulls++;c.enqueue(new Uint8Array([pulls]));},cancel(reason){cancelled=reason;}});
        const response=new Response(source);
        await new Promise(resolve=>setTimeout(resolve,0));
        const lazy=pulls<=1, same=response.body===source, unused=!response.bodyUsed;
        await response.body.cancel('stop');
        const locked=new ReadableStream(),reader=locked.getReader();let rejected=false;
        try{new Response(locked);}catch(e){rejected=e instanceof TypeError;}reader.releaseLock();
        let count=0;
        const bytes=await new Response(new ReadableStream({pull(c){count++;if(count<=3)c.enqueue(new Uint8Array([count]));else c.close();}})).arrayBuffer();
        return {lazy,same,unused,cancelled,used:response.bodyUsed,rejected,bytes:[...new Uint8Array(bytes)]};
    })()"#).await;
    assert_eq!(value, json!({"lazy":true,"same":true,"unused":true,"cancelled":"stop","used":true,"rejected":true,"bytes":[1,2,3]}));
}

#[tokio::test(flavor = "current_thread")]
async fn response_streams_reject_locked_bytes_and_forward_tee_failures() {
    let value = evaluate(r#"(async () => {
        const response=new Response('locked bytes'), reader=response.body.getReader();
        let cloneRejected=false,textRejected=false;
        try{response.clone();}catch(e){cloneRejected=e instanceof TypeError;}
        try{await response.text();}catch(e){textRejected=e instanceof TypeError;}
        reader.releaseLock();const text=await response.text();
        let controller;const branches=new ReadableStream({start(c){controller=c;c.enqueue(new Uint8Array([1]));}}).tee();
        await new Promise(resolve=>setTimeout(resolve,0));
        const branch=branches[0].getReader();
        const closed=branch.closed.then(()=>false,e=>e.message==='upstream error');
        controller.error(new Error('upstream error'));const sourceClosed=await closed;let readError=false;
        try{await branch.read();}catch(e){readError=e.message==='upstream error';}
        const cancellations=new ReadableStream({cancel(){return Promise.reject(new Error('cancel failed'));}}).tee();
        const settled=await Promise.allSettled(cancellations.map(b=>b.cancel()));
        return {cloneRejected,textRejected,text,closed:sourceClosed,readError,cancelRejected:settled.every(s=>s.status==='rejected'&&s.reason.message==='cancel failed')};
    })()"#).await;
    assert_eq!(value, json!({"cloneRejected":true,"textRejected":true,"text":"locked bytes","closed":true,"readError":true,"cancelRejected":true}));
}

#[tokio::test(flavor = "current_thread")]
async fn response_stream_clone_preserves_default_stream_chunk_identity() {
    let value = evaluate(r#"(async () => {
        const response = new Response(new ReadableStream({start(c) {c.enqueue(new Uint8Array([1])); c.close();}}));
        const copy = response.clone();
        const first = await response.body.getReader().read();
        first.value[0] = 9;
        return [...new Uint8Array(await copy.arrayBuffer())];
    })()"#).await;
    assert_eq!(value, json!([9]));
}

#[tokio::test(flavor = "current_thread")]
async fn consumed_response_body_attribute_is_a_locked_stream() {
    let value = evaluate(r#"(async () => {
        const failure = async action => { try { await action(); return 'none'; } catch (e) { return e.name; } };
        const untouched = new Response('x');
        await untouched.text();
        const touched = new Response('y');
        const stream = touched.body;
        const text = await touched.text();
        return {
            type: Object.prototype.toString.call(untouched.body),
            state: [untouched.bodyUsed, untouched.body.locked, untouched.body === untouched.body],
            sameStream: [touched.body === stream, stream.locked, text],
            rereads: [await failure(() => untouched.text()), await failure(() => untouched.body.getReader()),
                await failure(() => stream.getReader()), await failure(() => new Response(untouched.body))],
            nullBody: new Response(null).body,
        };
    })()"#).await;
    assert_eq!(value, json!({
        "type": "[object ReadableStream]",
        "state": [true, true, true],
        "sameStream": [true, true, "y"],
        "rereads": ["TypeError", "TypeError", "TypeError", "TypeError"],
        "nullBody": null
    }));
}
