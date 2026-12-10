const _mediaSourceSlots = new WeakMap();
const _mediaBufferSlots = new WeakMap();
const _mediaSourceUrls = new Map();
const _mediaSourceOwner = new WeakMap();
const _mediaBufferToken = {};
let _mediaSourceBytesAllocated = 0;

function _mediaSourceState(map, object) {
  const state = map.get(object);
  if (!state) throw new TypeError('Illegal invocation');
  return state;
}

function _mediaStateError(message) {
  return new DOMException(message, 'InvalidStateError');
}

class _MediaEventTarget {
  addEventListener(type, listener, options) { _eventTargetAdd(this, type, listener, options); }
  removeEventListener(type, listener, options) { _eventTargetRemove(this, type, listener, options); }
  dispatchEvent(event) { return _eventTargetDispatch(this, event, true); }
}

class MediaSource extends _MediaEventTarget {
  constructor() {
    super();
    _mediaSourceSlots.set(this, {readyState: 'closed', duration: NaN, buffers: new Map(), waiters: new Set(), connection: null});
  }

  static isTypeSupported(type) {
    const limit = __obscuraCore.ops.op_media_source_limit;
    return typeof limit === 'function' && _mediaSourceKind(type) !== null;
  }

  get readyState() { return _mediaSourceState(_mediaSourceSlots, this).readyState; }
  get duration() { return _mediaSourceState(_mediaSourceSlots, this).duration; }
  set duration(value) {
    const state = _mediaSourceState(_mediaSourceSlots, this);
    const duration = Number(value);
    if (Number.isNaN(duration) || duration < 0) throw new TypeError('Invalid MediaSource duration');
    if (state.readyState !== 'open' || [...state.buffers.values()].some(buffer => buffer.updating)) {
      throw _mediaStateError('MediaSource duration cannot change now');
    }
    const end = Math.max(0, ...[...state.buffers.values()].map(buffer =>
      _sourceBufferRanges(_mediaBufferSlots.get(buffer)).at(-1)?.[1] ?? 0));
    if (duration < end) throw _mediaStateError('Duration would truncate buffered media');
    if (state.duration === duration) return;
    state.duration = duration;
    const element = _mediaSourceOwner.get(this);
    if (element) setTimeout(() => element.dispatchEvent(new Event('durationchange')), 0);
  }
  get sourceBuffers() {
    return Object.freeze([..._mediaSourceState(_mediaSourceSlots, this).buffers.values()]);
  }
  get activeSourceBuffers() { return this.sourceBuffers; }

  addSourceBuffer(type) {
    const state = _mediaSourceState(_mediaSourceSlots, this);
    if (state.readyState !== 'open') throw _mediaStateError('MediaSource is not open');
    const kind = _mediaSourceKind(type);
    if (!kind) throw new DOMException('Unsupported media type', 'NotSupportedError');
    if (state.connection) throw _mediaStateError('SourceBuffer configuration is already in use');
    if (state.buffers.has(kind)) throw new DOMException('A SourceBuffer already exists for this track', 'QuotaExceededError');
    const buffer = new SourceBuffer(_mediaBufferToken, state, kind, /^\s*(audio|video)\/mp4\b/i.test(type));
    state.buffers.set(kind, buffer);
    return buffer;
  }

  removeSourceBuffer(buffer) {
    const state = _mediaSourceState(_mediaSourceSlots, this);
    const kind = _mediaBufferSlots.get(buffer)?.kind;
    if (!kind || state.buffers.get(kind) !== buffer) throw new DOMException('SourceBuffer not found', 'NotFoundError');
    if (state.connection) throw _mediaStateError('SourceBuffer configuration is already in use');
    _releaseMediaBuffer(buffer);
    state.buffers.delete(kind);
  }

  endOfStream(error) {
    const state = _mediaSourceState(_mediaSourceSlots, this);
    if (error !== undefined && error !== 'network' && error !== 'decode') throw new TypeError('Invalid end-of-stream error');
    if (state.readyState !== 'open' || [...state.buffers.values()].some(buffer => buffer.updating)) throw _mediaStateError('MediaSource cannot end during an append');
    state.readyState = 'ended';
    state.error = error;
    _notifyMediaSource(state);
    state.connection?.();
    setTimeout(() => _eventTargetDispatch(this, new Event('sourceended')), 0);
  }
}

class SourceBuffer extends _MediaEventTarget {
  constructor(token, source, kind, mp4) {
    super();
    if (token !== _mediaBufferToken) throw new TypeError('Illegal constructor');
    _mediaBufferSlots.set(this, {source, kind, chunks: [], bytes: 0, pending: null, mp4, timeline: _newWebmTimeline()});
  }

  get buffered() {
    const state = _mediaSourceState(_mediaBufferSlots, this);
    if (state.source.buffers.get(state.kind) !== this) throw _mediaStateError('SourceBuffer is detached');
    return _timeRanges(_sourceBufferRanges(state));
  }

  get updating() { return _mediaSourceState(_mediaBufferSlots, this).pending !== null; }

  appendBuffer(data) {
    const state = _mediaSourceState(_mediaBufferSlots, this);
    if (state.source.buffers.get(state.kind) !== this || state.source.readyState !== 'open' || state.pending) {
      throw _mediaStateError('SourceBuffer is not available for append');
    }
    const input = ArrayBuffer.isView(data)
      ? new Uint8Array(data.buffer, data.byteOffset, data.byteLength)
      : data instanceof ArrayBuffer ? new Uint8Array(data) : null;
    if (!input) throw new TypeError('Expected an ArrayBuffer or view');
    if (_mediaSourceBytesAllocated + input.byteLength > __obscuraCore.ops.op_media_source_limit()
        || state.chunks.length >= 8192) {
      throw new DOMException('MediaSource buffer is full', 'QuotaExceededError');
    }
    const pending = state.pending = {bytes: input.slice()};
    _mediaSourceBytesAllocated += pending.bytes.length;
    setTimeout(() => {
      if (state.pending !== pending) return;
      _eventTargetDispatch(this, new Event('updatestart'));
      if (state.pending !== pending) return;
      state.pending = null;
      if (pending.bytes.length) {
        state.timeline.starts.push(state.bytes);
        state.chunks.push(pending.bytes);
        state.bytes += pending.bytes.length;
        if (state.mp4) _indexMp4Timeline(state);
        else _indexWebmTimeline(state);
      }
      _notifyMediaSource(state.source);
      state.source.connection?.();
      _eventTargetDispatch(this, new Event('update'));
      _eventTargetDispatch(this, new Event('updateend'));
    }, 0);
  }

  abort() {
    const state = _mediaSourceState(_mediaBufferSlots, this);
    if (state.source.buffers.get(state.kind) !== this || state.source.readyState !== 'open') {
      throw _mediaStateError('SourceBuffer is detached');
    }
    _cancelMediaAppend(this);
  }
}

function _cancelMediaAppend(buffer) {
  const state = _mediaBufferSlots.get(buffer);
  if (!state?.pending) return;
  _mediaSourceBytesAllocated -= state.pending.bytes.length;
  state.pending = null;
  setTimeout(() => {
    _eventTargetDispatch(buffer, new Event('abort'));
    _eventTargetDispatch(buffer, new Event('updateend'));
  }, 0);
}

function _releaseMediaBuffer(buffer) {
  const state = _mediaBufferSlots.get(buffer);
  if (!state) return;
  _cancelMediaAppend(buffer);
  _mediaSourceBytesAllocated -= state.bytes;
  state.bytes = 0;
  state.chunks = [];
  state.timeline = _newWebmTimeline();
}

function _notifyMediaSource(state) {
  for (const waiter of state.waiters) waiter();
  state.waiters.clear();
}

function _setElementMediaSource(element, previous, source) {
  if (previous === source) return previous;
  if (previous && _mediaSourceOwner.get(previous) === element) {
    const state = _mediaSourceSlots.get(previous);
    for (const buffer of state.buffers.values()) _releaseMediaBuffer(buffer);
    state.buffers.clear();
    state.readyState = 'closed';
    state.duration = NaN;
    state.error = undefined;
    _mediaSourceOwner.delete(previous);
    _notifyMediaSource(state);
    setTimeout(() => _eventTargetDispatch(previous, new Event('sourceclose')), 0);
  }
  if (!source || _mediaSourceOwner.has(source)) return null;
  const state = _mediaSourceSlots.get(source);
  _mediaSourceOwner.set(source, element);
  state.readyState = 'open';
  setTimeout(() => {
    if (_mediaSourceOwner.get(source) === element) _eventTargetDispatch(source, new Event('sourceopen'));
  }, 0);
  return source;
}

async function _connectMediaSource(source, signal, open, append) {
  const state = _mediaSourceSlots.get(source);
  const buffers = () => [...state.buffers.values()].map(buffer => _mediaBufferSlots.get(buffer));
  while (state.readyState === 'open' && !signal.aborted
      && (!state.buffers.has('video') || buffers().some(buffer => !buffer.bytes))) {
    await new Promise(resolve => {
      const done = () => {
        signal.removeEventListener('abort', done);
        state.waiters.delete(done);
        resolve();
      };
      state.waiters.add(done);
      signal.addEventListener('abort', done, {once: true});
    });
  }
  if (signal.aborted || state.readyState === 'closed') throw _mediaStateError('MediaSource was detached');
  if (state.error || !state.buffers.has('video') || buffers().some(buffer => !buffer.bytes)) {
    throw new Error('MediaSource has no playable data');
  }
  open(state.buffers.has('audio'));
  const tracks = buffers().map(buffer => ({buffer, sent: 0}));
  const disconnect = () => {
    if (state.connection === pump) state.connection = null;
  };
  const pump = () => {
    for (const track of tracks) {
      while (track.sent < track.buffer.chunks.length) {
        if (!append(track.buffer.kind === 'audio', false, track.buffer.chunks[track.sent++])) {
          disconnect();
          return;
        }
      }
    }
    if (state.readyState === 'ended') {
      append(false, true, new Uint8Array(0));
      disconnect();
    }
  };
  state.connection = pump;
  signal.addEventListener('abort', disconnect, {once: true});
  pump();
}

function _mediaSourceKind(type) {
  const mime = String(type).trim();
  if (_videoTypeSupported(mime) || _mp4VideoTypeSupported(mime)) return 'video';
  if (typeof __obscuraCore.ops.op_video_has_mp4 === 'function'
      && /^audio\/mp4\s*;\s*codecs\s*=\s*(?:"mp4a\.40\.2"|mp4a\.40\.2)$/i.test(mime)) return 'audio';
  const media = _webmMediaType(mime);
  if (typeof __obscuraCore.ops.op_video_has_audio === 'function'
      && media?.kind === 'audio' && media.codecs?.length === 1 && media.codecs[0] === 'opus'
      && [...media.params].every(([key, value]) => key === 'channels' && /^(1|2)$/.test(value))) return 'audio';
  return null;
}

function _setMediaSourceDuration(source, duration) {
  if (source && Number.isFinite(duration)) {
    const state = _mediaSourceSlots.get(source);
    if (Number.isNaN(state.duration)) state.duration = duration;
  }
}

function _mediaEventHandlers(prototype, types) {
  for (const type of types) {
    const values = new WeakMap();
    Object.defineProperty(prototype, 'on' + type, {
      enumerable: true,
      configurable: true,
      get() { return values.get(this)?.callback ?? null; },
      set(callback) {
        const existing = values.get(this);
        if (typeof callback !== 'function') {
          if (existing) _eventTargetRemove(this, type, existing.listener);
          values.delete(this);
        } else if (existing) {
          existing.callback = callback;
        } else {
          const entry = {callback, listener: event => entry.callback.call(this, event)};
          values.set(this, entry);
          _eventTargetAdd(this, type, entry.listener);
        }
      },
    });
  }
}

_mediaEventHandlers(MediaSource.prototype, ['sourceopen', 'sourceended', 'sourceclose']);
_mediaEventHandlers(SourceBuffer.prototype, ['updatestart', 'update', 'updateend', 'abort', 'error']);

function _installMediaSource() {
  if (typeof __obscuraCore.ops.op_media_source_limit !== 'function') return;
  globalThis.MediaSource = MediaSource;
  globalThis.SourceBuffer = SourceBuffer;
}

const _timeRangesSlots = new WeakMap();
const _timeRangesToken = {};

class TimeRanges {
  constructor(token, ranges) {
    if (token !== _timeRangesToken) throw new TypeError('Illegal constructor');
    _timeRangesSlots.set(this, ranges);
  }

  get length() { return _mediaSourceState(_timeRangesSlots, this).length; }
  start(index) { return _timeRangeEndpoint(this, index, 0); }
  end(index) { return _timeRangeEndpoint(this, index, 1); }
}

function _timeRangeEndpoint(object, index, endpoint) {
  if (index === undefined) throw new TypeError('An index is required');
  const ranges = _mediaSourceState(_timeRangesSlots, object);
  const range = ranges[Number(index) >>> 0];
  if (!range) throw new DOMException('TimeRanges index is out of bounds', 'IndexSizeError');
  return range[endpoint];
}

function _timeRanges(ranges = []) {
  return new TimeRanges(_timeRangesToken, ranges.map(range => range.slice()));
}

function _newWebmTimeline() {
  return {offset: 0, starts: [], parents: [], scale: 0.001, cluster: null, tracks: new Map(), entry: null};
}

function _webmByte(buffer, offset) {
  let lo = 0;
  let hi = buffer.timeline.starts.length;
  while (lo + 1 < hi) {
    const mid = (lo + hi) >>> 1;
    if (buffer.timeline.starts[mid] <= offset) lo = mid;
    else hi = mid;
  }
  return buffer.chunks[lo]?.[offset - buffer.timeline.starts[lo]];
}

function _webmVint(buffer, offset, id = false) {
  const first = _webmByte(buffer, offset);
  if (!first) return null;
  const width = Math.clz32(first) - 23;
  if ((id && width > 4) || offset + width > buffer.bytes) return null;
  let value = id ? first : first & (255 >>> width);
  let unknown = !id && value === (255 >>> width);
  for (let i = 1; i < width; i++) {
    const byte = _webmByte(buffer, offset + i);
    value = value * 256 + byte;
    unknown &&= byte === 255;
  }
  return [unknown ? Infinity : value, width];
}

function _webmUint(buffer, start, end) {
  if (end - start > 8) return NaN;
  let value = 0;
  for (let offset = start; offset < end; offset++) value = value * 256 + _webmByte(buffer, offset);
  return value;
}

function _mergeWebmRange(ranges, start, end, tolerance) {
  let i = ranges.length;
  while (i && ranges[i - 1][1] + tolerance >= start) i--;
  let j = i;
  while (j < ranges.length && ranges[j][0] <= end + tolerance) {
    start = Math.min(start, ranges[j][0]);
    end = Math.max(end, ranges[j++][1]);
  }
  if (j > i || ranges.length < 2048) ranges.splice(i, j - i, [start, end]);
}

function _recordWebmBlock(buffer, start, end, duration) {
  const timeline = buffer.timeline;
  const number = _webmVint(buffer, start);
  if (!number || start + number[1] + 3 >= end || timeline.cluster === null) return;
  const track = timeline.tracks.get(number[0]);
  if (!track?.ranges) return;
  const offset = start + number[1];
  const raw = _webmUint(buffer, offset, offset + 2);
  const time = Math.max(0, (timeline.cluster + (raw << 16 >> 16)) * timeline.scale - track.delay);
  const step = time - track.previous;
  if (step > 0 && step <= 0.25) track.step ??= step;
  const tolerance = timeline.scale * 1.1;
  const previousDuration = track.duration || track.step;
  if (previousDuration && step > 0 && step <= previousDuration * 1.5 + tolerance) {
    _mergeWebmRange(track.ranges, track.previous, time, tolerance);
  }
  const length = duration || previousDuration;
  if (length) _mergeWebmRange(track.ranges, time, time + length, tolerance);
  track.previous = time;
}

function _indexWebmTimeline(buffer) {
  const timeline = buffer.timeline;
  const parents = timeline.parents;
  while (timeline.offset < buffer.bytes) {
    const offset = timeline.offset;
    while (parents.length && offset >= parents.at(-1).end) parents.pop();
    const id = _webmVint(buffer, offset, true);
    if (!id) return;
    const size = _webmVint(buffer, offset + id[1]);
    if (!size) return;
    const start = offset + id[1] + size[1];
    const end = start + size[0];
    const tag = id[0];
    if (parents.at(-1)?.id === 0x1f43b675 && parents.at(-1).end === Infinity
        && [0x1f43b675, 0x1549a966, 0x1654ae6b, 0x1c53bb6b, 0x1254c367, 0x114d9b74].includes(tag)) parents.pop();
    const parent = parents.at(-1);
    if (end > (parent?.end ?? Infinity)) return;
    if (tag === 0x18538067 || tag === 0x1549a966 || tag === 0x1654ae6b
        || tag === 0xae || tag === 0x1f43b675 || tag === 0xa0) {
      if (parents.length >= 6) return;
      if (tag === 0xae) timeline.entry = {number: null, type: 0, delay: 0, duration: 0, previous: NaN};
      if (tag === 0x1f43b675) timeline.cluster = null;
      parents.push({id: tag, end});
      timeline.offset = start;
      continue;
    }
    if (end > buffer.bytes) return;
    if (parent?.id === 0xae) {
      const entry = timeline.entry;
      if (tag === 0xd7) entry.number = _webmUint(buffer, start, end);
      if (tag === 0x83) entry.type = _webmUint(buffer, start, end);
      if (tag === 0x23e383) entry.duration = _webmUint(buffer, start, end) / 1e9;
      if (tag === 0x56aa) entry.delay = _webmUint(buffer, start, end) / 1e9;
      if (tag === 0x86 && end - start <= 16) {
        entry.codec = String.fromCharCode(...Array.from({length: end - start}, (_, i) => _webmByte(buffer, start + i)));
      }
      const supported = (entry.type === 1 && entry.codec === 'V_VP9') || (entry.type === 2 && entry.codec === 'A_OPUS');
      if (end === parent.end && entry.number > 0 && supported && !timeline.tracks.has(entry.number)
          && ![...timeline.tracks.values()].some(track => track.type === entry.type)) {
        entry.ranges = [];
        timeline.tracks.set(entry.number, entry);
      }
    } else if (parent?.id === 0x1549a966 && tag === 0x2ad7b1) {
      const scale = _webmUint(buffer, start, end) / 1e9;
      if (scale > 0 && scale <= 1) timeline.scale = scale;
    } else if (parent?.id === 0x1f43b675 && tag === 0xe7) {
      timeline.cluster = _webmUint(buffer, start, end);
    } else if (parent?.id === 0x1f43b675 && tag === 0xa3) {
      _recordWebmBlock(buffer, start, end);
    } else if (parent?.id === 0xa0) {
      if (tag === 0xa1) parent.block = [start, end];
      if (tag === 0x9b) parent.duration = _webmUint(buffer, start, end) * timeline.scale;
      if (end === parent.end && parent.block) _recordWebmBlock(buffer, ...parent.block, parent.duration);
    }
    timeline.offset = end;
  }
}

function _intersectMediaRanges(left, right) {
  const ranges = [];
  let i = 0;
  let j = 0;
  while (i < left.length && j < right.length) {
    const start = Math.max(left[i][0], right[j][0]);
    const end = Math.min(left[i][1], right[j][1]);
    if (start < end) ranges.push([start, end]);
    if (left[i][1] <= right[j][1]) i++;
    else j++;
  }
  return ranges;
}

function _sourceBufferRanges(buffer) {
  const tracks = [...buffer.timeline.tracks.values()];
  const selected = [tracks.find(track => buffer.mp4 ? track.kind === 0x76696465 : track.type === 1),
    tracks.find(track => buffer.mp4 ? track.kind === 0x736f756e : track.type === 2)].filter(Boolean);
  return selected.length ? selected.map(track => track.ranges).reduce(_intersectMediaRanges) : [];
}

function _mediaSourceRanges(source) {
  const state = _mediaSourceSlots.get(source);
  if (!state?.buffers.has('video')) return [];
  return [...state.buffers.values()].map(buffer => _sourceBufferRanges(_mediaBufferSlots.get(buffer)))
    .reduce(_intersectMediaRanges);
}

globalThis.TimeRanges = TimeRanges;

/* MP4 TIMELINE */
