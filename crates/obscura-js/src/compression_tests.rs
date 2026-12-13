use crate::runtime::ObscuraJsRuntime;
use serde_json::{json, Value};

async fn probe(script: &str) -> Value {
    probe_runtime(script).await.1
}

/// Runs `script` like `probe`, and hands back the runtime too so a test can
/// look at what the page left behind.
async fn probe_runtime(script: &str) -> (ObscuraJsRuntime, Value) {
    let mut rt = ObscuraJsRuntime::new();
    rt.set_dom(obscura_dom::parse_html("<!doctype html><body></body>"));
    rt.set_url("https://compression.test/");
    rt.run_page_init();
    rt.execute_script(
        "compression-regression",
        &format!(
            r#"
        globalThis.compressionResult = null;
        const bytes = text => new TextEncoder().encode(text);
        const text = buffer => new TextDecoder().decode(buffer);
        const fromHex = h => new Uint8Array(h.match(/../g).map(b => parseInt(b, 16)));
        // Writes each chunk, closes, and returns the concatenated output.
        const pump = async (stream, chunks) => {{
            const writer = stream.writable.getWriter();
            const reader = stream.readable.getReader();
            const parts = [];
            const reading = (async () => {{
                for (;;) {{
                    const {{ value, done }} = await reader.read();
                    if (done) return;
                    parts.push(value);
                }}
            }})();
            for (const chunk of chunks) await writer.write(chunk);
            await writer.close();
            await reading;
            const out = new Uint8Array(parts.reduce((n, p) => n + p.byteLength, 0));
            let at = 0;
            for (const part of parts) {{ out.set(part, at); at += part.byteLength; }}
            return {{ out, types: parts.map(p => Object.prototype.toString.call(p)) }};
        }};
        const failure = async (stream, chunks) => {{
            const writer = stream.writable.getWriter();
            const reader = stream.readable.getReader();
            // Output can arrive before the error, so read until the stream ends or fails.
            const read = (async () => {{
                try {{ while (!(await reader.read()).done); return null; }}
                catch (e) {{ return e.constructor.name + ': ' + e.message; }}
            }})();
            try {{
                for (const chunk of chunks) await writer.write(chunk);
                await writer.close();
            }} catch (e) {{
                return [e.constructor.name, await read];
            }}
            return ['no error', await read];
        }};
        (async () => {{ {script} }})().then(
            value => compressionResult = value,
            error => compressionResult = {{error: error.name, message: error.message}}
        );
    "#
        ),
    )
    .unwrap();
    rt.run_event_loop_bounded(1000).await.unwrap();
    let result = rt.evaluate("compressionResult").unwrap();
    (rt, result)
}

#[tokio::test]
async fn every_format_round_trips_through_the_streams() {
    let out = probe(r#"
        const input = bytes('obscura '.repeat(5000));
        const results = [];
        for (const format of ['deflate', 'deflate-raw', 'gzip']) {
            const packed = await pump(new CompressionStream(format), [input.subarray(0, 7), input.buffer.slice(7)]);
            // Feed the compressed bytes back one at a time, as a slow network would.
            const pieces = Array.from(packed.out, b => new Uint8Array([b]));
            const unpacked = await pump(new DecompressionStream(format), pieces);
            results.push([format, packed.out.byteLength < input.byteLength / 10,
                text(unpacked.out) === text(input), [...new Set(unpacked.types)]]);
        }
        return results;
    "#).await;
    assert_eq!(
        out,
        json!([
            ["deflate", true, true, ["[object Uint8Array]"]],
            ["deflate-raw", true, true, ["[object Uint8Array]"]],
            ["gzip", true, true, ["[object Uint8Array]"]],
        ])
    );
}

#[tokio::test]
async fn decompression_reads_data_from_other_compressors() {
    // Python's gzip.compress(b"hello", mtime=0), zlib.compress(b"hello") and
    // the same deflate body with no wrapper.
    let out = probe(r#"
        const decoded = [];
        for (const [format, hex] of [
            ['gzip', '1f8b08000000000002ffcb48cdc9c9070086a6103605000000'],
            ['deflate', '789ccb48cdc9c90700062c0215'],
            ['deflate-raw', 'cb48cdc9c90700'],
        ]) {
            decoded.push(text((await pump(new DecompressionStream(format), [fromHex(hex)])).out));
        }
        const source = new ReadableStream({
            start(controller) {
                controller.enqueue(fromHex('1f8b08000000000002ffcb48cdc9c9070086a6103605000000'));
                controller.close();
            },
        });
        const viaResponse = await new Response(source.pipeThrough(new DecompressionStream('gzip'))).text();
        return [decoded, viaResponse];
    "#).await;
    assert_eq!(out, json!([["hello", "hello", "hello"], "hello"]));
}

#[tokio::test]
async fn invalid_formats_chunks_and_data_are_type_errors() {
    let out = probe(r#"
        const construct = (Ctor, ...args) => { try { new Ctor(...args); return null; } catch (e) { return e.constructor.name + ': ' + e.message; } };
        const gzip = (await pump(new CompressionStream('gzip'), [bytes('payload')])).out;
        return [
            construct(CompressionStream, 'br'),
            construct(DecompressionStream, 'GZIP'),
            construct(CompressionStream),
            construct(CompressionStream, { toString() { return 'deflate'; } }),
            await failure(new CompressionStream('gzip'), ['not bytes']),
            await failure(new DecompressionStream('deflate'), [bytes('not zlib data')]),
            await failure(new DecompressionStream('gzip'), [gzip.subarray(0, gzip.length - 3)]),
            await failure(new DecompressionStream('gzip'), [gzip, new Uint8Array([0])]),
        ];
    "#).await;
    assert_eq!(out, json!([
        "TypeError: Failed to construct 'CompressionStream': Unsupported compression format: 'br'",
        "TypeError: Failed to construct 'DecompressionStream': Unsupported compression format: 'GZIP'",
        "TypeError: Failed to construct 'CompressionStream': 1 argument required, but only 0 present.",
        null,
        ["TypeError", "TypeError: The provided value is not of type '(ArrayBuffer or ArrayBufferView)'."],
        ["TypeError", "TypeError: The compressed data was not valid"],
        ["TypeError", "TypeError: Compressed input was truncated."],
        ["TypeError", "TypeError: Junk found after end of compressed data."],
    ]));
}

#[tokio::test]
async fn the_classes_have_the_generic_transform_stream_shape() {
    let out = probe(
        r#"
        const stream = new CompressionStream('deflate');
        const readable = Object.getOwnPropertyDescriptor(CompressionStream.prototype, 'readable');
        let illegal = null;
        try { readable.get.call({}); } catch (e) { illegal = e.constructor.name; }
        return [
            Object.prototype.toString.call(stream),
            Object.prototype.toString.call(new DecompressionStream('gzip')),
            stream.readable instanceof ReadableStream,
            stream.writable instanceof WritableStream,
            typeof readable.get, readable.enumerable,
            Object.keys(stream).length,
            illegal,
        ];
    "#,
    )
    .await;
    assert_eq!(
        out,
        json!([
            "[object CompressionStream]",
            "[object DecompressionStream]",
            true,
            true,
            "function",
            true,
            0,
            "TypeError",
        ])
    );
}

#[tokio::test]
async fn streams_ended_early_release_their_codecs() {
    // Each stream is torn down partway: the writable side aborted, the
    // readable side cancelled, or both. None may keep its codec open.
    let (rt, out) = probe_runtime(r#"
        const input = bytes('obscura '.repeat(5000));
        const results = [];
        for (const Stream of [CompressionStream, DecompressionStream]) {
            const format = 'gzip';
            const first = Stream === CompressionStream
                ? input.subarray(0, 100)
                : (await pump(new CompressionStream(format), [input])).out.subarray(0, 40);

            const aborted = new Stream(format);
            const abortWriter = aborted.writable.getWriter();
            await abortWriter.write(first);
            await abortWriter.abort(new Error('stop'));
            const abortRead = await aborted.readable.getReader().read().then(
                () => 'read', e => e.message);

            const cancelled = new Stream(format);
            const cancelWriter = cancelled.writable.getWriter();
            await cancelWriter.write(first);
            await cancelled.readable.cancel('done');

            const both = new Stream(format);
            const bothWriter = both.writable.getWriter();
            await bothWriter.write(first);
            await both.readable.cancel('done');
            await bothWriter.abort(new Error('stop'));

            results.push([Stream.name, abortRead]);
        }
        return results;
    "#).await;
    assert_eq!(
        out,
        json!([["CompressionStream", "stop"], ["DecompressionStream", "stop"]])
    );
    assert_eq!(rt.open_compression_codecs(), 0);
}

#[tokio::test]
async fn finished_and_failed_streams_hold_no_codec() {
    let (rt, out) = probe_runtime(r#"
        const packed = await pump(new CompressionStream('deflate'), [bytes('hello')]);
        const unpacked = await pump(new DecompressionStream('deflate'), [packed.out]);
        const failed = await failure(new DecompressionStream('gzip'), [bytes('not gzip')]);
        return [text(unpacked.out), failed[0]];
    "#).await;
    assert_eq!(out, json!(["hello", "TypeError"]));
    assert_eq!(rt.open_compression_codecs(), 0);
}
