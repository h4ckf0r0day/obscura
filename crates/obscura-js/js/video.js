const _videoSupported = () => typeof __obscuraCore.ops.op_video_open === 'function';

function _webmMediaType(type) {
  const [mime, ...parameters] = String(type).trim().toLowerCase().split(';');
  const kind = /^\s*(video|audio)\/webm\s*$/.exec(mime)?.[1];
  if (!kind) return null;
  const params = new Map();
  for (const parameter of parameters) {
    const match = /^\s*([a-z][a-z0-9-]*)\s*=\s*(?:"([^"]+)"|([^"\s]+))\s*$/.exec(parameter);
    if (!match || params.has(match[1])) return null;
    params.set(match[1], match[2] ?? match[3]);
  }
  const codecs = params.get('codecs')?.split(',').map(codec => codec.trim());
  params.delete('codecs');
  return {kind, params, codecs};
}

function _vp9WebmCodec(codec) {
  return /^(vp9(?:\.0)?|vp09)$/.test(codec)
    || /^vp09\.00\.(?:00|10|11|20|21|30|31|40|41|50|51|52|60|61|62)\.08(?:\.0[01]\.01\.01\.01\.00)?$/.test(codec);
}

function _videoTypeSupported(type) {
  if (!_videoSupported()) return false;
  const media = _webmMediaType(type);
  if (media?.kind !== 'video') return false;
  for (const [name, value] of media.params) {
    if (name === 'eotf' && value === 'bt709') continue;
    if ((name === 'width' || name === 'height') && /^\d+$/.test(value) && +value > 0 && +value <= 4096) continue;
    if ((name === 'bitrate' || name === 'framerate') && /^\d+(?:\.\d+)?$/.test(value)
        && Number.isFinite(+value) && +value > 0) continue;
    return false;
  }
  const {codecs} = media;
  if (!codecs) return true;
  if (codecs.length === 1) return _vp9WebmCodec(codecs[0]);
  return codecs.length === 2 && codecs.includes('opus') && codecs.some(_vp9WebmCodec)
    && typeof __obscuraCore.ops.op_video_has_audio === 'function';
}

function _mp4VideoTypeSupported(type) {
  if (typeof __obscuraCore.ops.op_video_has_mp4 !== 'function') return false;
  const match = /^video\/mp4(?:\s*;\s*codecs\s*=\s*(?:"([^"]+)"|([^"\s;]+)))?$/i.exec(String(type).trim());
  if (!match) return false;
  const codecs = (match[1] ?? match[2])?.toLowerCase().split(',').map(codec => codec.trim());
  if (!codecs) return true;
  const h264 = /^avc1\.(?:42|4d|64)[0-9a-f]{4}$/;
  return (codecs.length === 1 && h264.test(codecs[0]))
    || (codecs.length === 2 && codecs.some(codec => h264.test(codec)) && codecs.includes('mp4a.40.2'));
}

class HTMLVideoElement extends HTMLMediaElement {
  #media = null;
  #sourceObject = null;
  #sourceUrl = "";
  #hlsController = null;

  get poster() {
    const raw = this.getAttribute("poster");
    if (!raw) return "";
    try { return new URL(raw, this.baseURI || globalThis.location?.href || "about:blank").href; }
    catch (_error) { return raw; }
  }
  set poster(value) { this.setAttribute("poster", value); }

  canPlayType(type) { return _videoTypeSupported(type) || _mp4VideoTypeSupported(type) || (_hlsSupported() && _hlsType(type)) ? 'maybe' : ''; }

  get volume() { return super.volume; }
  set volume(value) {
    super.volume = value;
    this.#audioControl();
  }

  get muted() { return super.muted; }
  set muted(value) {
    super.muted = value;
    this.#audioControl();
  }

  #audioControl() {
    const media = this.#media;
    const control = __obscuraCore.ops.op_video_audio_control;
    if (media?.rid != null && typeof control === 'function') {
      control(this._nid, _realmFrameId, media.rid, media.started,
        media.startTime ?? media.time, this.muted ? 0 : this.volume);
    }
  }

  #source() {
    if (this.src) return this.src;
    for (const source of this.children) {
      const raw = source.getAttribute('src');
      const type = source.getAttribute('type');
      if (source.localName === 'source' && raw && (!type || this.canPlayType(type))) {
        try { return new URL(raw, this.baseURI).href; } catch {}
      }
    }
    return '';
  }

  #isHls(src) {
    if (!_hlsSupported() || !src) return false;
    try {
      const url = new URL(src);
      if (!['http:', 'https:'].includes(url.protocol)) return false;
      if (/\.m3u8$/i.test(url.pathname)) return true;
      return !this.src && [...this.children].some(source => {
        const raw = source.getAttribute('src');
        if (source.localName !== 'source' || !raw || !_hlsType(source.getAttribute('type'))) return false;
        try { return new URL(raw, source.baseURI).href === src; } catch { return false; }
      });
    } catch {
      return false;
    }
  }

  #attachSource(src) {
    if (this.#sourceUrl !== src) {
      this.#hlsController?.abort();
      this.#hlsController = null;
      this.#sourceUrl = src;
      const hls = this.#isHls(src);
      const source = hls ? new MediaSource() : _mediaSourceUrls.get(src);
      this.#sourceObject = _setElementMediaSource(this, this.#sourceObject, source);
      if (hls && this.#sourceObject) {
        const controller = this.#hlsController = new AbortController();
        _loadHlsSource(this.#sourceObject, src, controller.signal).catch(error => {
          const media = this.#media;
          if (media?.sourceObject === source) this.#fail(media, String(error));
        });
      }
    }
    return this.#sourceObject;
  }

  load() {
    this.#resetDecoder();
    if (typeof __obscuraCore.ops.op_media_source_limit === 'function') {
      if (this.#hlsController) this.#sourceUrl = null;
      const src = this.#source();
      if (this.#attachSource(src)) this.#prepare(src);
    }
  }

  #resetDecoder() {
    const media = this.#media;
    if (!media) return;
    this.#media = null;
    clearTimeout(media.timer);
    media.controller.abort();
    if (media.rid !== null) __obscuraCore.ops.op_video_close(this._nid, _realmFrameId, media.rid);
    __obscuraCore.ops.op_video_clear(this._nid, _realmFrameId);
  }

  async play() {
    if (!_videoSupported()) return super.play();
    const src = this.#source();
    if (!src) return super.play();
    const media = this.#prepare(src);
    media.paused = false;
    try {
      await media.loading;
    } catch (error) {
      if (this.#media !== media) throw new DOMException('Media source changed', 'AbortError');
      this.#fail(media);
      throw new DOMException(String(error), 'NotSupportedError');
    }
    if (this.#media !== media || media.paused) {
      throw new DOMException('Playback was interrupted', 'AbortError');
    }
    if (!media.started) {
      media.started = true;
      media.startTime = media.resumeTime ?? media.time;
      media.anchor = performance.now() - media.startTime * 1000;
      this.#audioControl();
      this.dispatchEvent(new Event('play'));
      this.dispatchEvent(new Event('playing'));
      this.#advance(media);
    }
  }

  #prepare(src, target = 0) {
    const existing = this.#media;
    if (existing?.src === src && !existing.ended && !existing.error) return existing;
    if (existing?.error && this.#hlsController) this.#sourceUrl = null;
    this.#resetDecoder();
    const media = this.#media = {
      src, sourceObject: this.#attachSource(src), rid: null, timer: null, paused: true, started: false, ended: false,
      target, time: target, width: 0, height: 0, frame: null, reading: false, seeking: target > 0,
      controller: new AbortController(), error: null, duration: NaN,
    };
    media.loading = Promise.resolve().then(() => this.#loadFirstFrame(media));
    media.loading.catch(() => this.#fail(media));
    return media;
  }

  async #loadFirstFrame(media) {
    if (this.#media !== media) return;
    this.dispatchEvent(new Event('loadstart'));
    const ops = __obscuraCore.ops;
    if (media.sourceObject) {
      await _connectMediaSource(media.sourceObject, media.controller.signal,
        audio => { media.rid = ops.op_video_stream_open(this._nid, _realmFrameId, audio, media.target); },
        (audio, finished, bytes) => ops.op_video_stream_append(
          this._nid, _realmFrameId, media.rid, audio, finished, bytes));
    } else {
      const bytes = await this.#fetchBytes(media);
      if (this.#media !== media) return;
      media.rid = ops.op_video_open(this._nid, _realmFrameId, bytes, new Uint8Array(0), media.target);
    }
    if (this.#media !== media) return;
    const frame = await __obscuraCore.ops.op_video_next(this._nid, _realmFrameId, media.rid);
    if (!frame.length) throw new Error('Video contains no decodable frames');
    if (this.#media !== media) return;
    this.#present(media, frame);
    if (Number.isFinite(media.duration)) this.dispatchEvent(new Event('durationchange'));
    this.dispatchEvent(new Event('loadedmetadata'));
    this.dispatchEvent(new Event('loadeddata'));
    this.dispatchEvent(new Event('canplay'));
  }

  async #fetchBytes(media) {
    const response = await _fetch(media.src, { signal: media.controller.signal }, 'Media');
    if (!response.ok) throw new Error('Video request failed');
    const bytes = new Uint8Array(await response.arrayBuffer());
    media.downloaded = true;
    return bytes;
  }

  #present(media, frame) {
    const header = new DataView(frame.buffer, frame.byteOffset, 24);
    media.time = header.getFloat64(0, true);
    media.width = header.getUint32(8, true);
    media.height = header.getUint32(12, true);
    media.duration = header.getFloat64(16, true);
    _setMediaSourceDuration(media.sourceObject, media.duration);
    if (!__obscuraCore.ops.op_canvas_register_surface(this._nid, media.width, media.height,
      frame.subarray(24), _realmFrameId)) {
      throw new RangeError('Video surface unavailable');
    }
    __obscuraCore.ops.op_canvas_paint_damage(this._nid, _realmFrameId);
  }

  #advance(media) {
    if (this.#media !== media || !media.started || media.reading) return;
    if (this.#source() !== media.src) {
      this.load();
      return;
    }
    if (!media.frame) {
      media.reading = true;
      const requestedAt = performance.now();
      __obscuraCore.ops.op_video_next(this._nid, _realmFrameId, media.rid).then(frame => {
        media.reading = false;
        if (this.#media !== media) return;
        if (media.sourceObject && media.started && frame.length) {
          const time = new DataView(frame.buffer, frame.byteOffset, 8).getFloat64(0, true);
          if (requestedAt <= media.anchor + time * 1000 && performance.now() > media.anchor + time * 1000 + 50) {
            media.startTime = time;
            media.anchor = performance.now() - time * 1000;
            __obscuraCore.ops.op_video_audio_control?.(this._nid, _realmFrameId, media.rid, false, time, 0);
            this.#audioControl();
          }
        }
        media.frame = frame;
        this.#advance(media);
      }).catch(() => this.#fail(media));
      return;
    }
    if (!media.frame.length) {
      const duration = this.duration;
      const endTime = Number.isFinite(duration) ? Math.max(media.time, duration) : media.time;
      media.timer = setTimeout(() => {
        if (this.#media !== media || !media.started) return;
        media.ended = true;
        media.paused = true;
        media.started = false;
        media.time = endTime;
        __obscuraCore.ops.op_video_close(this._nid, _realmFrameId, media.rid);
        media.rid = null;
        this.dispatchEvent(new Event('timeupdate'));
        this.dispatchEvent(new Event('ended'));
      }, Math.max(0, media.anchor + endTime * 1000 - performance.now()));
      return;
    }
    const frame = media.frame;
    const timestamp = new DataView(frame.buffer, frame.byteOffset, 8).getFloat64(0, true);
    media.timer = setTimeout(() => {
      if (this.#media !== media || !media.started) return;
      media.frame = null;
      try { this.#present(media, frame); }
      catch { this.#fail(media); return; }
      this.dispatchEvent(new Event('timeupdate'));
      this.#advance(media);
    }, Math.max(0, media.anchor + timestamp * 1000 - performance.now()));
  }

  #fail(media, message = 'Video decoding failed') {
    if (this.#media !== media || media.error) return;
    if (media.rid !== null) __obscuraCore.ops.op_video_close(this._nid, _realmFrameId, media.rid);
    media.rid = null;
    media.controller.abort();
    media.started = false;
    media.paused = true;
    if (media.sourceObject === this.#sourceObject) this.#hlsController?.abort();
    media.error = { code: 3, message };
    this.dispatchEvent(new Event('error'));
  }

  pause() {
    const media = this.#media;
    if (!media || media.paused) return;
    if (media.started) {
      const elapsed = Math.max(media.time, (performance.now() - media.anchor) / 1000);
      media.resumeTime = Number.isFinite(media.duration) ? Math.min(elapsed, media.duration) : elapsed;
    }
    media.paused = true;
    media.started = false;
    clearTimeout(media.timer);
    this.#audioControl();
    this.dispatchEvent(new Event('pause'));
  }

  get paused() { return this.#media?.paused ?? true; }
  get ended() { return this.#media?.ended ?? false; }
  get currentTime() { return this.#media?.time ?? 0; }
  set currentTime(value) {
    if (!_videoSupported() || !this.#media) { super.currentTime = value; return; }
    const requested = Number(value);
    if (!Number.isFinite(requested)) throw new TypeError('Invalid playback time');
    const previous = this.#media;
    const duration = this.duration;
    const high = Number.isFinite(duration) ? Math.max(0, duration - 0.001) : Infinity;
    const target = Math.max(0, Math.min(high, requested));
    const playing = !previous.paused;
    this.#resetDecoder();
    const media = this.#prepare(previous.src, target);
    media.seeking = true;
    this.dispatchEvent(new Event('seeking'));
    media.loading.then(() => {
      if (this.#media !== media) return;
      media.seeking = false;
      this.dispatchEvent(new Event('timeupdate'));
      this.dispatchEvent(new Event('seeked'));
    }, () => { media.seeking = false; });
    if (playing) this.play().catch(() => {});
  }
  get buffered() {
    const media = this.#media;
    if (media?.sourceObject) return _timeRanges(_mediaSourceRanges(media.sourceObject));
    return this.#downloadedRanges(media);
  }
  get seekable() {
    const media = this.#media;
    if (media?.sourceObject) return _timeRanges(_mediaSourceRanges(media.sourceObject));
    return this.#downloadedRanges(media);
  }
  #downloadedRanges(media) {
    return _timeRanges(media?.downloaded && media.width && Number.isFinite(media.duration) && media.duration > 0
      ? [[0, media.duration]] : []);
  }
  get seeking() { return this.#media?.seeking ?? false; }
  get duration() {
    const source = this.#media?.sourceObject;
    return source ? source.duration : this.#media?.duration ?? NaN;
  }
  get currentSrc() { return this.#media?.src ?? ''; }
  get readyState() { return this.videoWidth ? this.HAVE_CURRENT_DATA : this.HAVE_NOTHING; }
  get networkState() {
    if (!this.#media) return this.NETWORK_EMPTY;
    if (this.error) return this.NETWORK_NO_SOURCE;
    return this.videoWidth ? this.NETWORK_IDLE : this.NETWORK_LOADING;
  }
  get error() { return this.#media?.error ?? null; }
  get videoWidth() { return this.#media?.width ?? 0; }
  get videoHeight() { return this.#media?.height ?? 0; }
}
_markNative(HTMLVideoElement.prototype.canPlayType);
_markNative(HTMLVideoElement.prototype.play);
_markNative(HTMLVideoElement.prototype.load);
_markNative(HTMLVideoElement.prototype.pause);

/* HLS */
