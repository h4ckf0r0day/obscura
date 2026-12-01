function _mp4Number(buffer, offset, count) {
  let value = 0;
  for (let i = 0; i < count; i++) value = value * 256 + _webmByte(buffer, offset + i);
  return value;
}

function _mp4Box(buffer, offset, limit) {
  if (offset + 8 > limit) return null;
  let length = _mp4Number(buffer, offset, 4);
  let header = 8;
  if (length === 1) {
    if (offset + 16 > limit) return null;
    length = _mp4Number(buffer, offset + 8, 8);
    header = 16;
  }
  if (length < header || length > limit - offset) return null;
  return {offset, start: offset + header, end: offset + length, type: _mp4Number(buffer, offset + 4, 4)};
}

function* _mp4Children(buffer, box) {
  for (let offset = box.start; offset < box.end;) {
    const child = _mp4Box(buffer, offset, box.end);
    if (!child) return;
    yield child;
    offset = child.end;
  }
}

function _mp4Child(buffer, box, type) {
  for (const child of _mp4Children(buffer, box)) {
    if (child.type === type) return child;
  }
  return null;
}

function _mp4InitTracks(buffer, moov) {
  const tracks = new Map();
  for (const trak of _mp4Children(buffer, moov)) {
    if (trak.type !== 0x7472616b || tracks.size >= 2) continue;
    const tkhd = _mp4Child(buffer, trak, 0x746b6864);
    const mdia = _mp4Child(buffer, trak, 0x6d646961);
    if (!tkhd || !mdia) continue;
    const mdhd = _mp4Child(buffer, mdia, 0x6d646864);
    const hdlr = _mp4Child(buffer, mdia, 0x68646c72);
    if (!mdhd || !hdlr || hdlr.end - hdlr.start < 12) continue;
    const kind = _mp4Number(buffer, hdlr.start + 8, 4);
    if (kind !== 0x76696465 && kind !== 0x736f756e) continue;
    if ([...tracks.values()].some(track => track.kind === kind)) continue;
    const read = box => {
      const offset = box.start + (_webmByte(buffer, box.start) === 1 ? 20 : 12);
      return offset + 4 <= box.end ? _mp4Number(buffer, offset, 4) : 0;
    };
    const id = read(tkhd);
    const scale = read(mdhd);
    if (id && scale) tracks.set(id, {kind, scale, duration: 0, size: 0, ranges: []});
  }
  const mvex = _mp4Child(buffer, moov, 0x6d766578);
  if (!mvex) return tracks;
  for (const trex of _mp4Children(buffer, mvex)) {
    if (trex.type !== 0x74726578 || trex.end - trex.start < 24) continue;
    const track = tracks.get(_mp4Number(buffer, trex.start + 4, 4));
    if (!track) continue;
    track.duration = _mp4Number(buffer, trex.start + 12, 4);
    track.size = _mp4Number(buffer, trex.start + 16, 4);
  }
  return tracks;
}

function _mp4Run(buffer, run, defaults, state, fragment, data) {
  if (run.end - run.start < 8) return false;
  const flags = _mp4Number(buffer, run.start + 1, 3);
  const count = _mp4Number(buffer, run.start + 4, 4);
  if (count > 65536 - fragment.samples) return false;
  fragment.samples += count;
  const signed = value => value | 0;
  let offset = run.start + 8;
  if (flags & 1) {
    if (offset + 4 > run.end) return false;
    state.data = state.base + signed(_mp4Number(buffer, offset, 4));
    offset += 4;
  }
  if (flags & 4) offset += 4;
  const columns = [0x100, 0x200, 0x400, 0x800].filter(flag => flags & flag);
  if (offset + count * columns.length * 4 > run.end || state.data < data.start) return false;
  for (let i = 0; i < count; i++) {
    const duration = flags & 0x100 ? _mp4Number(buffer, offset, 4) : defaults.duration;
    if (flags & 0x100) offset += 4;
    const size = flags & 0x200 ? _mp4Number(buffer, offset, 4) : defaults.size;
    if (flags & 0x200) offset += 4;
    if (flags & 0x400) offset += 4;
    let composition = 0;
    if (flags & 0x800) {
      composition = _mp4Number(buffer, offset, 4);
      if (_webmByte(buffer, run.start) === 1) composition = signed(composition);
      offset += 4;
    }
    if (!duration || !size || state.data + size > data.end) return false;
    const start = state.decode + composition;
    const end = start + duration;
    if (!Number.isSafeInteger(end)) return false;
    if (end > 0) _mergeWebmRange(state.ranges, Math.max(0, start) / defaults.scale, end / defaults.scale, 0);
    state.decode += duration;
    state.data += size;
  }
  return true;
}

function _mp4Fragment(buffer, moof, data) {
  const fragment = {samples: 0};
  for (const traf of _mp4Children(buffer, moof)) {
    if (traf.type !== 0x74726166) continue;
    const tfhd = _mp4Child(buffer, traf, 0x74666864);
    const tfdt = _mp4Child(buffer, traf, 0x74666474);
    if (!tfhd || !tfdt || tfhd.end - tfhd.start < 8 || tfdt.end - tfdt.start < 8) continue;
    const track = buffer.timeline.tracks.get(_mp4Number(buffer, tfhd.start + 4, 4));
    if (!track) continue;
    const flags = _mp4Number(buffer, tfhd.start + 1, 3);
    const width = _webmByte(buffer, tfdt.start) === 1 ? 8 : 4;
    let offset = tfhd.start + 8;
    if (offset + (flags & 1 ? 8 : 0) + (flags & 2 ? 4 : 0)
        + (flags & 8 ? 4 : 0) + (flags & 16 ? 4 : 0) + (flags & 32 ? 4 : 0) > tfhd.end
        || tfdt.start + 4 + width > tfdt.end) continue;
    const base = flags & 1 ? _mp4Number(buffer, offset, 8) : moof.offset;
    if (flags & 1) offset += 8;
    if (flags & 2) offset += 4;
    const duration = flags & 8 ? _mp4Number(buffer, offset, 4) : track.duration;
    if (flags & 8) offset += 4;
    const size = flags & 16 ? _mp4Number(buffer, offset, 4) : track.size;
    const state = {base, data: data.start, decode: _mp4Number(buffer, tfdt.start + 4, width), ranges: []};
    let valid = true;
    for (const run of _mp4Children(buffer, traf)) {
      if (run.type === 0x7472756e && !_mp4Run(buffer, run, {duration, size, scale: track.scale}, state, fragment, data)) {
        valid = false;
        break;
      }
    }
    if (valid) {
      for (const [start, end] of state.ranges) _mergeWebmRange(track.ranges, start, end, 0);
    }
  }
}

function _indexMp4Timeline(buffer) {
  const timeline = buffer.timeline;
  for (;;) {
    const box = _mp4Box(buffer, timeline.offset, buffer.bytes);
    if (!box) return;
    timeline.offset = box.end;
    if (box.type === 0x6d6f6f76) timeline.tracks = _mp4InitTracks(buffer, box);
    if (box.type === 0x6d6f6f66) timeline.fragment = box;
    if (box.type === 0x6d646174 && timeline.fragment) {
      _mp4Fragment(buffer, timeline.fragment, box);
      timeline.fragment = null;
    }
  }
}
