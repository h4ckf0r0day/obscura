function _hlsSupported() {
  return typeof __obscuraCore.ops.op_video_has_mp4 === 'function'
    && typeof __obscuraCore.ops.op_video_stream_open === 'function';
}

function _hlsType(type) {
  return /^(application\/(?:vnd\.apple\.mpegurl|x-mpegurl)|audio\/(?:mpegurl|x-mpegurl))$/i.test(String(type).trim());
}

function _hlsUrl(value, base) {
  const url = new URL(value, base);
  if (!['http:', 'https:'].includes(url.protocol) || url.username || url.password) {
    throw new Error('Unsupported HLS resource URL');
  }
  return url.href;
}

function _hlsAttributes(text) {
  const attributes = new Map();
  for (const match of text.matchAll(/(?:^|,)([A-Z0-9-]+)=(?:"([^"]*)"|([^,]*))/g)) {
    attributes.set(match[1], match[2] ?? match[3]);
  }
  return attributes;
}

async function _hlsFetch(url, signal) {
  const response = await _fetch(url, {signal}, 'Media');
  if (!response.ok) throw new Error('HLS request failed');
  return response;
}

async function _hlsPlaylist(url, signal, allowMaster) {
  const response = await _hlsFetch(url, signal);
  const base = _hlsUrl(response.url || url, url);
  const bytes = await response.arrayBuffer();
  if (bytes.byteLength > 256 * 1024) throw new Error('HLS playlist is too large');
  const [header, ...lines] = new TextDecoder('utf-8', {fatal: true}).decode(bytes).split(/\r?\n/);
  if (header.trim() !== '#EXTM3U') throw new Error('Invalid HLS playlist');
  const variants = [];
  const segments = [];
  let nextVariant = null;
  let duration = 0;
  let totalDuration = 0;
  let init = null;
  let ended = false;
  for (const raw of lines) {
    const line = raw.trim();
    if (!line) continue;
    if (line.startsWith('#EXT-X-STREAM-INF:')) {
      if (!allowMaster || nextVariant) throw new Error('Invalid HLS master playlist');
      nextVariant = _hlsAttributes(line.slice(18));
    } else if (line.startsWith('#EXT-X-MAP:')) {
      const attributes = _hlsAttributes(line.slice(11));
      if (!attributes.get('URI') || attributes.has('BYTERANGE')) throw new Error('Unsupported HLS initialization map');
      const map = _hlsUrl(attributes.get('URI'), base);
      if (init && init !== map) throw new Error('HLS initialization map changed');
      init = map;
    } else if (line.startsWith('#EXTINF:')) {
      duration = Number(line.slice(8).split(',')[0]);
      if (!Number.isFinite(duration) || duration <= 0) throw new Error('Invalid HLS segment duration');
    } else if (line === '#EXT-X-ENDLIST') {
      ended = true;
    } else if (line.startsWith('#EXT-X-KEY:')) {
      if (_hlsAttributes(line.slice(11)).get('METHOD') !== 'NONE') throw new Error('Encrypted HLS is unsupported');
    } else if (line.startsWith('#EXT-X-BYTERANGE:') || line === '#EXT-X-DISCONTINUITY' || line === '#EXT-X-GAP') {
      throw new Error('Unsupported HLS segment layout');
    } else if (!line.startsWith('#')) {
      if (nextVariant) {
        const codecs = nextVariant.get('CODECS');
        if (!nextVariant.has('AUDIO') && (!codecs || _mp4VideoTypeSupported('video/mp4; codecs="' + codecs + '"'))) {
          variants.push({url: _hlsUrl(line, base), bandwidth: Number(nextVariant.get('BANDWIDTH')) || Infinity});
        }
        nextVariant = null;
      } else {
        if (!init || !duration || ended || segments.length >= 4096) throw new Error('Unsupported HLS media playlist');
        segments.push(_hlsUrl(line, base));
        totalDuration += duration;
        duration = 0;
      }
    }
  }
  if (variants.length && !segments.length) {
    variants.sort((left, right) => left.bandwidth - right.bandwidth);
    return _hlsPlaylist(variants[0].url, signal, false);
  }
  if (!segments.length || !ended || duration || nextVariant) throw new Error('Expected a finite fMP4 HLS playlist');
  return {init, segments, duration: totalDuration};
}

function _hlsAppend(buffer, bytes, signal) {
  signal.throwIfAborted();
  return new Promise((resolve, reject) => {
    const cleanup = () => {
      buffer.removeEventListener('updateend', done);
      signal.removeEventListener('abort', aborted);
    };
    const done = () => { cleanup(); resolve(); };
    const aborted = () => { cleanup(); reject(signal.reason); };
    buffer.addEventListener('updateend', done, {once: true});
    signal.addEventListener('abort', aborted, {once: true});
    try { buffer.appendBuffer(bytes); }
    catch (error) { cleanup(); reject(error); }
  });
}

async function _loadHlsSource(source, url, signal) {
  try {
    const playlist = await _hlsPlaylist(url, signal, true);
    signal.throwIfAborted();
    source.duration = playlist.duration;
    const buffer = source.addSourceBuffer('video/mp4');
    for (const resource of [playlist.init, ...playlist.segments]) {
      const response = await _hlsFetch(resource, signal);
      await _hlsAppend(buffer, await response.arrayBuffer(), signal);
    }
    source.endOfStream();
  } catch (error) {
    if (signal.aborted || source.readyState !== 'open') return;
    source.endOfStream('network');
    throw error;
  }
}
