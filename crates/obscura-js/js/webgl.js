// Compiled only into the experimental native-webgl build. Graphics start on first getContext.
let __obscuraInitializeWebGL, __obscuraWebGL2Context;
const __obscuraCreateWebGL = (() => {
  const ops = __obscuraCore.ops;
  const contexts = new WeakMap();
  const objects = new WeakMap();
  const getContextRecord = WeakMap.prototype.get.bind(contexts);
  const setContextRecord = WeakMap.prototype.set.bind(contexts);
  const getObjectRecord = WeakMap.prototype.get.bind(objects);
  const setObjectRecord = WeakMap.prototype.set.bind(objects);
  const assignRecord = Object.assign, encodeOptions = JSON.stringify;
  const toFloat = Math.fround, finiteFloat = Number.isFinite;
  const recordPrototype = Object.create(null);
  const ownerArray = Array.from.bind(Array);
  const OwnerFloat32Array = Float32Array;
  const OwnerInt32Array = Int32Array;
  const OwnerUint32Array = Uint32Array;
  const createObject = Object.create;
  const scheduleMicrotask = queueMicrotask;
  const isArrayBufferView = ArrayBuffer.isView;
  const token = {};
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const BufferBytes = Uint8Array, PackedWords = Uint16Array;
  const BufferView = DataView;
  const typedArrayPrototype = Object.getPrototypeOf(BufferBytes.prototype);
  const typedArrayKind = Function.prototype.call.bind(Object.getOwnPropertyDescriptor(typedArrayPrototype, Symbol.toStringTag).get);
  const byteLength = Function.prototype.call.bind(Object.getOwnPropertyDescriptor(typedArrayPrototype, 'byteLength').get);
  const byteOffset = Function.prototype.call.bind(Object.getOwnPropertyDescriptor(typedArrayPrototype, 'byteOffset').get);
  const byteBuffer = Function.prototype.call.bind(Object.getOwnPropertyDescriptor(typedArrayPrototype, 'buffer').get);
  const setBytes = Function.prototype.call.bind(BufferBytes.prototype.set);
  const writeUint16 = Function.prototype.call.bind(BufferView.prototype.setUint16);
  const writeUint32 = Function.prototype.call.bind(BufferView.prototype.setUint32);
  const writeFloat32 = Function.prototype.call.bind(BufferView.prototype.setFloat32);
  const readUint32 = Function.prototype.call.bind(BufferView.prototype.getUint32);
  const bufferResizable = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, 'resizable')?.get;
  const constants = {
  "DEPTH_BUFFER_BIT": 256,
  "STENCIL_BUFFER_BIT": 1024,
  "COLOR_BUFFER_BIT": 16384,
  "POINTS": 0,
  "LINES": 1,
  "LINE_LOOP": 2,
  "LINE_STRIP": 3,
  "TRIANGLES": 4,
  "TRIANGLE_STRIP": 5,
  "TRIANGLE_FAN": 6,
  "ZERO": 0,
  "ONE": 1,
  "SRC_COLOR": 768,
  "ONE_MINUS_SRC_COLOR": 769,
  "SRC_ALPHA": 770,
  "ONE_MINUS_SRC_ALPHA": 771,
  "DST_ALPHA": 772,
  "ONE_MINUS_DST_ALPHA": 773,
  "DST_COLOR": 774,
  "ONE_MINUS_DST_COLOR": 775,
  "SRC_ALPHA_SATURATE": 776,
  "FUNC_ADD": 32774,
  "BLEND_EQUATION": 32777,
  "BLEND_EQUATION_RGB": 32777,
  "BLEND_EQUATION_ALPHA": 34877,
  "FUNC_SUBTRACT": 32778,
  "FUNC_REVERSE_SUBTRACT": 32779,
  "BLEND_DST_RGB": 32968,
  "BLEND_SRC_RGB": 32969,
  "BLEND_DST_ALPHA": 32970,
  "BLEND_SRC_ALPHA": 32971,
  "CONSTANT_COLOR": 32769,
  "ONE_MINUS_CONSTANT_COLOR": 32770,
  "CONSTANT_ALPHA": 32771,
  "ONE_MINUS_CONSTANT_ALPHA": 32772,
  "BLEND_COLOR": 32773,
  "ARRAY_BUFFER": 34962,
  "ELEMENT_ARRAY_BUFFER": 34963,
  "ARRAY_BUFFER_BINDING": 34964,
  "ELEMENT_ARRAY_BUFFER_BINDING": 34965,
  "STREAM_DRAW": 35040,
  "STATIC_DRAW": 35044,
  "DYNAMIC_DRAW": 35048,
  "BUFFER_SIZE": 34660,
  "BUFFER_USAGE": 34661,
  "CURRENT_VERTEX_ATTRIB": 34342,
  "FRONT": 1028,
  "BACK": 1029,
  "FRONT_AND_BACK": 1032,
  "TEXTURE_2D": 3553,
  "CULL_FACE": 2884,
  "BLEND": 3042,
  "DITHER": 3024,
  "STENCIL_TEST": 2960,
  "DEPTH_TEST": 2929,
  "SCISSOR_TEST": 3089,
  "POLYGON_OFFSET_FILL": 32823,
  "SAMPLE_ALPHA_TO_COVERAGE": 32926,
  "SAMPLE_COVERAGE": 32928,
  "NO_ERROR": 0,
  "INVALID_ENUM": 1280,
  "INVALID_VALUE": 1281,
  "INVALID_OPERATION": 1282,
  "OUT_OF_MEMORY": 1285,
  "CW": 2304,
  "CCW": 2305,
  "LINE_WIDTH": 2849,
  "ALIASED_POINT_SIZE_RANGE": 33901,
  "ALIASED_LINE_WIDTH_RANGE": 33902,
  "CULL_FACE_MODE": 2885,
  "FRONT_FACE": 2886,
  "DEPTH_RANGE": 2928,
  "DEPTH_WRITEMASK": 2930,
  "DEPTH_CLEAR_VALUE": 2931,
  "DEPTH_FUNC": 2932,
  "STENCIL_CLEAR_VALUE": 2961,
  "STENCIL_FUNC": 2962,
  "STENCIL_FAIL": 2964,
  "STENCIL_PASS_DEPTH_FAIL": 2965,
  "STENCIL_PASS_DEPTH_PASS": 2966,
  "STENCIL_REF": 2967,
  "STENCIL_VALUE_MASK": 2963,
  "STENCIL_WRITEMASK": 2968,
  "STENCIL_BACK_FUNC": 34816,
  "STENCIL_BACK_FAIL": 34817,
  "STENCIL_BACK_PASS_DEPTH_FAIL": 34818,
  "STENCIL_BACK_PASS_DEPTH_PASS": 34819,
  "STENCIL_BACK_REF": 36003,
  "STENCIL_BACK_VALUE_MASK": 36004,
  "STENCIL_BACK_WRITEMASK": 36005,
  "VIEWPORT": 2978,
  "SCISSOR_BOX": 3088,
  "COLOR_CLEAR_VALUE": 3106,
  "COLOR_WRITEMASK": 3107,
  "UNPACK_ALIGNMENT": 3317,
  "PACK_ALIGNMENT": 3333,
  "MAX_TEXTURE_SIZE": 3379,
  "MAX_VIEWPORT_DIMS": 3386,
  "SUBPIXEL_BITS": 3408,
  "RED_BITS": 3410,
  "GREEN_BITS": 3411,
  "BLUE_BITS": 3412,
  "ALPHA_BITS": 3413,
  "DEPTH_BITS": 3414,
  "STENCIL_BITS": 3415,
  "POLYGON_OFFSET_UNITS": 10752,
  "POLYGON_OFFSET_FACTOR": 32824,
  "TEXTURE_BINDING_2D": 32873,
  "SAMPLE_BUFFERS": 32936,
  "SAMPLES": 32937,
  "SAMPLE_COVERAGE_VALUE": 32938,
  "SAMPLE_COVERAGE_INVERT": 32939,
  "COMPRESSED_TEXTURE_FORMATS": 34467,
  "DONT_CARE": 4352,
  "FASTEST": 4353,
  "NICEST": 4354,
  "GENERATE_MIPMAP_HINT": 33170,
  "BYTE": 5120,
  "UNSIGNED_BYTE": 5121,
  "SHORT": 5122,
  "UNSIGNED_SHORT": 5123,
  "INT": 5124,
  "UNSIGNED_INT": 5125,
  "FLOAT": 5126,
  "DEPTH_COMPONENT": 6402,
  "ALPHA": 6406,
  "RGB": 6407,
  "RGBA": 6408,
  "LUMINANCE": 6409,
  "LUMINANCE_ALPHA": 6410,
  "UNSIGNED_SHORT_4_4_4_4": 32819,
  "UNSIGNED_SHORT_5_5_5_1": 32820,
  "UNSIGNED_SHORT_5_6_5": 33635,
  "FRAGMENT_SHADER": 35632,
  "VERTEX_SHADER": 35633,
  "MAX_VERTEX_ATTRIBS": 34921,
  "MAX_VERTEX_UNIFORM_VECTORS": 36347,
  "MAX_VARYING_VECTORS": 36348,
  "MAX_COMBINED_TEXTURE_IMAGE_UNITS": 35661,
  "MAX_VERTEX_TEXTURE_IMAGE_UNITS": 35660,
  "MAX_TEXTURE_IMAGE_UNITS": 34930,
  "MAX_FRAGMENT_UNIFORM_VECTORS": 36349,
  "SHADER_TYPE": 35663,
  "DELETE_STATUS": 35712,
  "LINK_STATUS": 35714,
  "VALIDATE_STATUS": 35715,
  "ATTACHED_SHADERS": 35717,
  "ACTIVE_UNIFORMS": 35718,
  "ACTIVE_ATTRIBUTES": 35721,
  "SHADING_LANGUAGE_VERSION": 35724,
  "CURRENT_PROGRAM": 35725,
  "NEVER": 512,
  "LESS": 513,
  "EQUAL": 514,
  "LEQUAL": 515,
  "GREATER": 516,
  "NOTEQUAL": 517,
  "GEQUAL": 518,
  "ALWAYS": 519,
  "KEEP": 7680,
  "REPLACE": 7681,
  "INCR": 7682,
  "DECR": 7683,
  "INVERT": 5386,
  "INCR_WRAP": 34055,
  "DECR_WRAP": 34056,
  "VENDOR": 7936,
  "RENDERER": 7937,
  "VERSION": 7938,
  "NEAREST": 9728,
  "LINEAR": 9729,
  "NEAREST_MIPMAP_NEAREST": 9984,
  "LINEAR_MIPMAP_NEAREST": 9985,
  "NEAREST_MIPMAP_LINEAR": 9986,
  "LINEAR_MIPMAP_LINEAR": 9987,
  "TEXTURE_MAG_FILTER": 10240,
  "TEXTURE_MIN_FILTER": 10241,
  "TEXTURE_WRAP_S": 10242,
  "TEXTURE_WRAP_T": 10243,
  "TEXTURE": 5890,
  "TEXTURE_CUBE_MAP": 34067,
  "TEXTURE_BINDING_CUBE_MAP": 34068,
  "TEXTURE_CUBE_MAP_POSITIVE_X": 34069,
  "TEXTURE_CUBE_MAP_NEGATIVE_X": 34070,
  "TEXTURE_CUBE_MAP_POSITIVE_Y": 34071,
  "TEXTURE_CUBE_MAP_NEGATIVE_Y": 34072,
  "TEXTURE_CUBE_MAP_POSITIVE_Z": 34073,
  "TEXTURE_CUBE_MAP_NEGATIVE_Z": 34074,
  "MAX_CUBE_MAP_TEXTURE_SIZE": 34076,
  "TEXTURE0": 33984,
  "TEXTURE1": 33985,
  "TEXTURE2": 33986,
  "TEXTURE3": 33987,
  "TEXTURE4": 33988,
  "TEXTURE5": 33989,
  "TEXTURE6": 33990,
  "TEXTURE7": 33991,
  "TEXTURE8": 33992,
  "TEXTURE9": 33993,
  "TEXTURE10": 33994,
  "TEXTURE11": 33995,
  "TEXTURE12": 33996,
  "TEXTURE13": 33997,
  "TEXTURE14": 33998,
  "TEXTURE15": 33999,
  "TEXTURE16": 34000,
  "TEXTURE17": 34001,
  "TEXTURE18": 34002,
  "TEXTURE19": 34003,
  "TEXTURE20": 34004,
  "TEXTURE21": 34005,
  "TEXTURE22": 34006,
  "TEXTURE23": 34007,
  "TEXTURE24": 34008,
  "TEXTURE25": 34009,
  "TEXTURE26": 34010,
  "TEXTURE27": 34011,
  "TEXTURE28": 34012,
  "TEXTURE29": 34013,
  "TEXTURE30": 34014,
  "TEXTURE31": 34015,
  "ACTIVE_TEXTURE": 34016,
  "REPEAT": 10497,
  "CLAMP_TO_EDGE": 33071,
  "MIRRORED_REPEAT": 33648,
  "FLOAT_VEC2": 35664,
  "FLOAT_VEC3": 35665,
  "FLOAT_VEC4": 35666,
  "INT_VEC2": 35667,
  "INT_VEC3": 35668,
  "INT_VEC4": 35669,
  "BOOL": 35670,
  "BOOL_VEC2": 35671,
  "BOOL_VEC3": 35672,
  "BOOL_VEC4": 35673,
  "FLOAT_MAT2": 35674,
  "FLOAT_MAT3": 35675,
  "FLOAT_MAT4": 35676,
  "SAMPLER_2D": 35678,
  "SAMPLER_CUBE": 35680,
  "VERTEX_ATTRIB_ARRAY_ENABLED": 34338,
  "VERTEX_ATTRIB_ARRAY_SIZE": 34339,
  "VERTEX_ATTRIB_ARRAY_STRIDE": 34340,
  "VERTEX_ATTRIB_ARRAY_TYPE": 34341,
  "VERTEX_ATTRIB_ARRAY_NORMALIZED": 34922,
  "VERTEX_ATTRIB_ARRAY_POINTER": 34373,
  "VERTEX_ATTRIB_ARRAY_BUFFER_BINDING": 34975,
  "IMPLEMENTATION_COLOR_READ_TYPE": 35738,
  "IMPLEMENTATION_COLOR_READ_FORMAT": 35739,
  "COMPILE_STATUS": 35713,
  "LOW_FLOAT": 36336,
  "MEDIUM_FLOAT": 36337,
  "HIGH_FLOAT": 36338,
  "LOW_INT": 36339,
  "MEDIUM_INT": 36340,
  "HIGH_INT": 36341,
  "FRAMEBUFFER": 36160,
  "RENDERBUFFER": 36161,
  "RGBA4": 32854,
  "RGB5_A1": 32855,
  "RGB565": 36194,
  "DEPTH_COMPONENT16": 33189,
  "STENCIL_INDEX8": 36168,
  "DEPTH_STENCIL": 34041,
  "RENDERBUFFER_WIDTH": 36162,
  "RENDERBUFFER_HEIGHT": 36163,
  "RENDERBUFFER_INTERNAL_FORMAT": 36164,
  "RENDERBUFFER_RED_SIZE": 36176,
  "RENDERBUFFER_GREEN_SIZE": 36177,
  "RENDERBUFFER_BLUE_SIZE": 36178,
  "RENDERBUFFER_ALPHA_SIZE": 36179,
  "RENDERBUFFER_DEPTH_SIZE": 36180,
  "RENDERBUFFER_STENCIL_SIZE": 36181,
  "FRAMEBUFFER_ATTACHMENT_OBJECT_TYPE": 36048,
  "FRAMEBUFFER_ATTACHMENT_OBJECT_NAME": 36049,
  "FRAMEBUFFER_ATTACHMENT_TEXTURE_LEVEL": 36050,
  "FRAMEBUFFER_ATTACHMENT_TEXTURE_CUBE_MAP_FACE": 36051,
  "COLOR_ATTACHMENT0": 36064,
  "DEPTH_ATTACHMENT": 36096,
  "STENCIL_ATTACHMENT": 36128,
  "DEPTH_STENCIL_ATTACHMENT": 33306,
  "NONE": 0,
  "FRAMEBUFFER_COMPLETE": 36053,
  "FRAMEBUFFER_INCOMPLETE_ATTACHMENT": 36054,
  "FRAMEBUFFER_INCOMPLETE_MISSING_ATTACHMENT": 36055,
  "FRAMEBUFFER_INCOMPLETE_DIMENSIONS": 36057,
  "FRAMEBUFFER_UNSUPPORTED": 36061,
  "FRAMEBUFFER_BINDING": 36006,
  "RENDERBUFFER_BINDING": 36007,
  "MAX_RENDERBUFFER_SIZE": 34024,
  "INVALID_FRAMEBUFFER_OPERATION": 1286,
  "UNPACK_FLIP_Y_WEBGL": 37440,
  "UNPACK_PREMULTIPLY_ALPHA_WEBGL": 37441,
  "CONTEXT_LOST_WEBGL": 37442,
  "UNPACK_COLORSPACE_CONVERSION_WEBGL": 37443,
  "BROWSER_DEFAULT_WEBGL": 37444,
  "RGB8": 32849,
  "RGBA8": 32856
};
  const INVALID_ENUM = 0x0500, INVALID_VALUE = 0x0501, INVALID_OPERATION = 0x0502, OUT_OF_MEMORY = 0x0505;
  const debugRendererInfoPrototype = Object.defineProperties({}, {
    UNMASKED_VENDOR_WEBGL: { value: 0x9245, enumerable: true },
    UNMASKED_RENDERER_WEBGL: { value: 0x9246, enumerable: true },
    [Symbol.toStringTag]: { value: 'WebGLDebugRendererInfo', configurable: true }
  });
  function context(gl) {
    let s = getContextRecord(gl);
    if (!s) {
      s = ops.op_native_webgl_metadata(gl, undefined, 0);
      if (!s) throw new TypeError('Illegal invocation');
      setContextRecord(gl, s);
    }
    return s;
  }
  function objectData(object) {
    let data = getObjectRecord(object);
    if (!data) {
      if (object === null || (typeof object !== 'object' && typeof object !== 'function')) return undefined;
      data = ops.op_native_webgl_metadata(object, undefined, 1);
      if (data) setObjectRecord(object, data);
    }
    return data;
  }
  function error(s, value) { if (!s.lost) s.errors.add(value); }
  function lose(s, simulated = false) {
    if (s.lost) return;
    s.lost = true;
    s.errors.clear();
    s.lossError = true;
    try { ops.op_native_webgl_destroy(s.node, s.frameId); } catch (_) {}
    if (!s.initializing) s.owner.lost(s, simulated);
  }
  function lossContext(object) {
    const record = objectData(object);
    if (record?.kind !== 'LoseContext') throw new TypeError('Illegal invocation');
    return record.context;
  }
  const loseContextPrototype = {
    loseContext() {
      const s = lossContext(this);
      if (!alive(s)) { s.errors.add(INVALID_OPERATION); return; }
      lose(s, true);
    },
    restoreContext() {
      const s = lossContext(this);
      if (!s.restorable) { s.errors.add(INVALID_OPERATION); return; }
      if (!s.restorePending) s.owner.restore(s);
    }
  };
  Object.defineProperty(loseContextPrototype, Symbol.toStringTag, { value: 'WebGLLoseContext', configurable: true });
  function alive(s) {
    if (s.lost) return false;
    try {
      if (!ops.op_native_webgl_status(s.node, s.frameId)) lose(s);
    } catch (_) { lose(s); }
    return !s.lost;
  }
  function bytes(size) { return new BufferBytes(size); }
  function command(op, words = [], floats = false, count = words.length) {
    const data = bytes(1 + 4 * count), view = new BufferView(byteBuffer(data));
    data[0] = op;
    for (let i = 0; i < count; i++) {
      if (floats) writeFloat32(view, 1 + 4 * i, words[i], true);
      else writeUint32(view, 1 + 4 * i, words[i], true);
    }
    return data;
  }
  function append(parts) {
    let size = 0;
    for (let i = 0; i < parts.length; i++) size += byteLength(parts[i]);
    const out = bytes(size);
    let offset = 0;
    for (let i = 0; i < parts.length; i++) { setBytes(out, parts[i], offset); offset += byteLength(parts[i]); }
    return out;
  }
  function words(values, floats = false, count = values.length, offset = 0) {
    const data = bytes(4 * count), view = new BufferView(byteBuffer(data));
    const write = floats ? writeFloat32 : writeUint32;
    for (let i = 0; i < count; i++) write(view, i * 4, values[offset + i], true);
    return data;
  }
  function named(op, id, name, tail = []) {
    const text = encoder.encode(String(name));
    return append([command(op, [id, text.length]), text, ...tail]);
  }
  function send(s, commands, tracked) {
    if (!alive(s)) return null;
    const header = bytes(14), view = new BufferView(byteBuffer(header));
    setBytes(header, [79, 71, 76, 49]);
    writeUint32(view, 4, Math.max(1, s.canvas.width), true);
    writeUint32(view, 8, Math.max(1, s.canvas.height), true);
    writeUint16(view, 12, commands.length, true);
    try {
      const parts = [header];
      for (let i = 0; i < commands.length; i++) parts[i + 1] = commands[i];
      const result = ops.op_native_webgl_execute(s.node, s.frameId, append(parts), tracked);
      const buffer = byteBuffer(result), start = byteOffset(result), size = byteLength(result);
      const data = new BufferView(buffer, start, size);
      let offset = 0;
      const count = readUint32(data, offset, true); offset += 4;
      for (let i = 0; i < count; i++) {
        offset += 4;
        error(s, readUint32(data, offset, true)); offset += 4;
      }
      const length = readUint32(data, offset, true); offset += 4;
      const replies = [];
      for (let i = 0; i < length; i++) {
        const length = readUint32(data, offset, true); offset += 4;
        replies[i] = new BufferBytes(buffer, start + offset, length); offset += length;
      }
      if (offset !== size) throw new Error('Invalid native graphics response');
      return { replies, ok: count === 0, header: view };
    } catch (_) { lose(s); return null; }
  }
  function invoke(s, data) { return send(s, [data]); }
  function query(s, data) { return invoke(s, data)?.replies[0] || null; }
  function intReply(s, data, fallback = 0) {
    const reply = query(s, data);
    return reply?.length === 4 ? new DataView(reply.buffer, reply.byteOffset, 4).getInt32(0, true) : fallback;
  }
  function present(s) {
    if (!alive(s)) return false;
    try { if (!ops.op_native_webgl_present(s.node, s.frameId)) lose(s); }
    catch (_) { lose(s); }
    return !s.lost;
  }
  function damage(s) {
    if (s.framebuffer || s.lost) return;
    try {
      if (!ops.op_native_webgl_mark_dirty(s.node, s.frameId)) { lose(s); return; }
    } catch (_) { lose(s); return; }
    if (s.presentQueued) return;
    s.presentQueued = true;
    s.owner.present(s);
  }
  // Native names can repeat after restoration. The context wrapper (and
  // its cross-realm metadata) survives, but resource generations do not.
  function sameContext(s, data) {
    return data?.context === s && data.epoch === s.epoch;
  }
  function resource(s, object, kind, nullable = false, deleted = false) {
    if (object == null && nullable) return null;
    const data = objectData(object);
    if (object != null && (!data || data.kind !== kind)) throw new TypeError('Expected WebGL' + kind);
    if (!sameContext(s, data)) { error(s, INVALID_OPERATION); return undefined; }
    if (data.deleted && !retained(data)) {
      error(s, kind === 'Shader' || kind === 'Program' ? INVALID_VALUE : INVALID_OPERATION); return undefined;
    }
    return data;
  }
  function retained(data) {
    return data.kind === 'Shader' ? data.attachments > 0
      : data.kind === 'Program' && data.context.program === data.object;
  }
  function collectProgram(s, program) {
    const data = objectData(program);
    if (!data || !data.deleted || s.program === program || data.collected) return;
    data.collected = true;
    for (const shader of data.attached) objectData(shader).attachments--;
    data.attached.clear();
  }
  function nameValid(s, name) {
    if (name.length > 256 || /[^\x01-\x7f]/.test(name)) { error(s, INVALID_VALUE); return false; }
    return true;
  }
  function indexValid(s, index) {
    if (!Number.isInteger(index) || index < 0 || index >= s.maxAttributes) { error(s, INVALID_VALUE); return false; }
    return true;
  }
  function signedOffset(value) {
    let offset = Math.trunc(+value);
    if (!Number.isFinite(offset)) return 0;
    if (offset >= 9223372036854775808 || offset < -9223372036854775808) {
      offset %= 18446744073709551616;
      if (offset >= 9223372036854775808) offset -= 18446744073709551616;
      else if (offset < -9223372036854775808) offset += 18446744073709551616;
    }
    return offset;
  }
  function attributeValue(gl, index, components, data, argumentCount, sequence) {
    const s = context(gl);
    if (argumentCount < (sequence ? 2 : components + 1)) throw new TypeError('Missing vertex attribute arguments');
    index >>>= 0;
    const values = [0, 0, 0, 1];
    let count = 0;
    if (sequence && data instanceof Float32Array) {
      count = Math.min(components, data.length);
      for (let i = 0; i < count; i++) values[i] = data[i];
    } else {
      if (data === null || (typeof data !== 'object' && typeof data !== 'function')) throw new TypeError('Expected a float sequence');
      for (const value of data) {
        const number = +value;
        if (count < components) values[count++] = number;
      }
    }
    if (!alive(s)) return;
    if (count < components) { error(s, INVALID_VALUE); return; }
    if (!indexValid(s, index)) return;
    invoke(s, append([command(78, [index]), words(values, true)]));
  }
  function bufferSourceBytes(input, pin = false) {
    const source = ops.op_native_webgl_buffer_source(input, pin);
    if (!source) return null;
    if (source[2] === 0) {
      let resizable = false;
      try { resizable = bufferResizable?.call(source[0]) || false; } catch (_) {}
      if (resizable) throw new TypeError('Resizable buffers are not supported');
      return new BufferBytes(0);
    }
    return new BufferBytes(source[0], source[1], source[2]);
  }
  function bufferSlot(s, target) {
    if (target === 0x8892) return 'arrayBuffer';
    if (target === 0x8893) return 'elementBuffer';
    if (s.webgl2) {
      if (target === 0x8f36) return 'copyReadBuffer';
      if (target === 0x8f37) return 'copyWriteBuffer';
      if (target === 0x8a11) return 'uniformBuffer';
      if (target === 0x8c8e) return 'feedbackBuffer';
    }
    return null;
  }
  // Reject aliases before transfers, including those with zero-length data.
  // For a draw, only unpaused capture uses the indexed outputs.
  function feedbackAlias(s, object) {
    const tf = s.feedback ? objectData(s.feedback) : s.feedbackDefault;
    if (!tf?.bindings || (object === undefined && !tf.capturing)) return false;
    for (const buffer of tf.bindings.values()) {
      if (object !== undefined && object !== buffer) continue;
      if (buffer === s.arrayBuffer || buffer === s.copyReadBuffer || buffer === s.copyWriteBuffer ||
          buffer === s.uniformBuffer) return true;
      for (const uniform of s.uniformBindings.values()) if (uniform === buffer) return true;
    }
    return false;
  }
  function boundBuffer(s, target, queryOnly = false) {
    const slot = bufferSlot(s, target);
    if (!slot) { error(s, INVALID_ENUM); return; }
    const object = s[slot];
    if (!queryOnly && object && s.webgl2 && feedbackAlias(s, object)) {
      error(s, INVALID_OPERATION); return;
    }
    // A VAO can retain a deleted element buffer. Allow indirect operations
    // only through its current binding, never through bindBuffer itself.
    if (s.webgl2 && target === 0x8893 && object) {
      const b = objectData(object);
      if (sameContext(s, b) && b.kind === 'Buffer' && b.target === target) return b;
    }
    return resource(s, object, 'Buffer');
  }
  function canRunConversion(value) {
    return value !== null && (typeof value === 'object' || typeof value === 'function');
  }
  function bufferViewRange(s, input, source, args) {
    // Element offsets are relative to the view. DataView is byte-addressed.
    // Use the internal typed-array kind even across realms and transfers.
    let stride = 1;
    switch (typedArrayKind(input)) {
      case 'Int16Array': case 'Uint16Array': case 'Float16Array': stride = 2; break;
      case 'Int32Array': case 'Uint32Array': case 'Float32Array': stride = 4; break;
      case 'Float64Array': case 'BigInt64Array': case 'BigUint64Array': stride = 8; break;
    }
    // Offsets are unsigned long long. The high half of that range cannot
    // fit any view, so reject negative signed representations as well.
    const start = signedOffset(args[3]) * stride;
    const requested = args.length > 4 ? (args[4] >>> 0) * stride : 0;
    const remaining = byteLength(source) - start;
    if (start < 0 || requested > remaining) { error(s, INVALID_VALUE); return null; }
    if (!remaining) return bytes(0);
    return new BufferBytes(byteBuffer(source), byteOffset(source) + start, requested || remaining);
  }
  function transferBufferRange(gl, args, read) {
    const s = read ? context2(gl) : context(gl);
    if (args.length < 3) throw new TypeError('Missing buffer transfer arguments');
    const target = args[0] >>> 0, offset = signedOffset(args[1]), input = args[2];
    const ranged = s.webgl2 && args.length > 3;
    if ((read || ranged) && !isArrayBufferView(input)) throw new TypeError('Expected an ArrayBufferView');
    const source = bufferSourceBytes(input);
    if (!source) throw new TypeError('Expected a BufferSource');
    const data = ranged ? bufferViewRange(s, input, source, args) : source;
    if (!data || !alive(s)) return;
    const b = boundBuffer(s, target); if (!b) return;
    if (offset > 0x7fffffff) { error(s, INVALID_OPERATION); return; }
    const size = b.size || 0, length = byteLength(data);
    if (offset < 0 || offset > size || length > size - offset) { error(s, INVALID_VALUE); return; }
    if (!length) return;
    if (read) {
      const reply = invoke(s, command(107, [b.id, target, offset, length]));
      const bytes = reply?.replies[0];
      if (reply?.ok && bytes && byteLength(bytes) === length && byteLength(data) === length)
        setBytes(data, bytes);
    } else {
      invoke(s, append([command(81, [b.id, target, offset, length]), data]));
    }
  }
  function viewBytes(data) {
    if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
    if (data instanceof ArrayBuffer) return new Uint8Array(data);
    return null;
  }
  const classes = {};
  for (const kind of ['Buffer', 'Framebuffer', 'Program', 'Renderbuffer', 'Shader', 'Texture', 'UniformLocation', 'VertexArrayObject', 'TransformFeedback', 'Sync', 'Query']) {
    const cls = class {
      constructor(key, state) {
        if (key !== token) throw new TypeError('Illegal constructor');
        state.epoch = state.context.epoch;
        ops.op_native_webgl_metadata(this, state, 1);
        setObjectRecord(this, state);
      }
    };
    Object.defineProperty(cls, 'name', { value: 'WebGL' + kind });
    Object.defineProperty(cls.prototype, Symbol.toStringTag, { value: 'WebGL' + kind, configurable: true });
    classes[kind] = cls;
    globalThis['WebGL' + kind] = cls;
  }
  class WebGLContextEvent extends Event {
    constructor(type, options = {}) {
      super(type, options);
      Object.defineProperty(this, 'statusMessage', { value: String(options?.statusMessage || ''), enumerable: true });
    }
  }
  class WebGLActiveInfo {
    constructor(key, size, type, name) {
      if (key !== token) throw new TypeError('Illegal constructor');
      Object.defineProperties(this, { size: { value: size, enumerable: true }, type: { value: type, enumerable: true }, name: { value: name, enumerable: true } });
    }
  }
  class WebGLShaderPrecisionFormat {
    constructor(key, rangeMin, rangeMax, precision) {
      if (key !== token) throw new TypeError('Illegal constructor');
      Object.defineProperties(this, { rangeMin: { value: rangeMin, enumerable: true }, rangeMax: { value: rangeMax, enumerable: true }, precision: { value: precision, enumerable: true } });
    }
  }
  function create(gl, kind, op, extra = []) {
    const s = context(gl);
    // WebGL objects created during loss start invalidated. They own no
    // native name, and cannot become valid when a new session starts.
    if (!alive(s)) return s.owner.resource(kind, {
      __proto__: recordPrototype, context: s, kind, id: 0, deleted: true
    });
    const id = (s.next[kind] || 0) + 1;
    if (id > 0xffffffff) { error(s, OUT_OF_MEMORY); return null; }
    s.next[kind] = id;
    const record = { __proto__: recordPrototype, context: s, kind, id, deleted: false, ...kind === 'Program' ? { generation: 0, attached: new Set() } : {} };
    // Pass the actual wrapper to the native owner for weak tracking. Bound
    // textures and framebuffer attachments are still held by ordinary JS refs.
    const tracked = kind === 'Texture' || kind === 'Framebuffer' || kind === 'Sync' || kind === 'Query'
      ? s.owner.resource(kind, record) : undefined;
    if (!send(s, [command(op, [id, ...extra])], tracked)?.ok) return null;
    const object = tracked ?? s.owner.resource(kind, record);
    objectData(object).object = object;
    return object;
  }
  function remove(gl, object, kind, op) {
    const s = context(gl);
    if (!alive(s) || object == null) return;
    const raw = objectData(object);
    if (sameContext(s, raw) && raw.kind === kind && raw.deleted) return;
    const data = resource(s, object, kind, false, true);
    if (!data) return;
    if (invoke(s, command(op, [data.id]))?.ok) {
      data.deleted = true;
      if (kind === 'Program') collectProgram(s, object);
      return true;
    }
  }
  function parameter(s, pname) {
    const reply = query(s, command(61, [pname]));
    if (!reply || reply.length !== 264) return null;
    const view = new DataView(reply.buffer, reply.byteOffset, reply.byteLength);
    const kind = view.getUint32(0, true), count = view.getUint32(4, true);
    if (kind === 4) return decoder.decode(reply.subarray(8, 8 + count));
    return numericResult(s, view, kind, count);
  }
  function numericResult(s, view, kind, count) {
    if ((kind !== 5 && (kind < 1 || kind > 3)) || !count || count > (view.byteLength - 8) / 4) return null;
    const out = [];
    for (let i = 0; i < count; i++) {
      const pos = 8 + i * 4;
      out.push(kind === 2 ? view.getFloat32(pos, true) : kind === 5 ? readUint32(view, pos, true) : view.getInt32(pos, true));
    }
    if (kind === 3) return count === 1 ? !!out[0] : s.owner.array(out.map(Boolean));
    if (count === 1) return out[0];
    if (kind === 5) return s.owner.uintArray(out);
    return kind === 2 ? s.owner.floatArray(out) : s.owner.intArray(out);
  }
  function uniform(s, location) {
    if (location === null) return null;
    const data = resource(s, location, 'UniformLocation');
    if (!data) return undefined;
    const program = objectData(data.program);
    if (data.program !== s.program || data.generation !== program.generation) { error(s, INVALID_OPERATION); return undefined; }
    return data;
  }
  function setUniform(gl, args, components, kind, rows = components) {
    const matrix = kind === 'matrix', unsigned = kind === 'ui' || kind === 'uiv';
    const s = unsigned || rows !== components ? context2(gl) : context(gl);
    const integer = unsigned || kind === 'i' || kind === 'iv';
    const scalar = kind === 'i' || kind === 'f' || kind === 'ui';
    if (args.length < (matrix ? 3 : scalar ? components + 1 : 2)) throw new TypeError('Missing uniform arguments');
    const location = args[0];
    if (location != null && objectData(location)?.kind !== 'UniformLocation') throw new TypeError('Expected WebGLUniformLocation');
    let values, count, offset = 0;
    if (scalar) {
      values = [];
      for (let i = 1; i <= components; i++) values.push(unsigned ? args[i] >>> 0 : integer ? args[i] | 0 : +args[i]);
      count = components;
    } else {
      const index = matrix ? 2 : 1, data = args[index];
      const typed = typedArrayKind(data) === (unsigned ? 'Uint32Array' : integer ? 'Int32Array' : 'Float32Array');
      if (typed) {
        values = data;
      } else {
        if (data === null || (typeof data !== 'object' && typeof data !== 'function')) throw new TypeError('Expected a numeric sequence');
        values = [];
        for (const value of data) {
          if (values.length === 4096) { error(s, INVALID_VALUE); return; }
          values.push(unsigned ? value >>> 0 : integer ? value | 0 : +value);
        }
      }
      // WebGL2 ranges count scalar elements. Conversion of either argument
      // can detach the input view, so take its intrinsic size afterwards.
      if (s.webgl2 && args.length > index + 1) offset = signedOffset(args[index + 1]);
      const requested = s.webgl2 && args.length > index + 2 ? args[index + 2] >>> 0 : 0;
      const available = (typed ? byteLength(data) / 4 : values.length) - offset;
      count = requested || available;
      if (offset < 0 || count > available) { error(s, INVALID_VALUE); return; }
    }
    if (!alive(s)) return;
    if (count <= 0 || count > 4096) { error(s, INVALID_VALUE); return; }
    // Coercion can relink or switch programs. Check location validity after conversion.
    const target = uniform(s, location ?? null);
    if (!target) return;
    if ((matrix && !s.webgl2 && args[1]) || count % (matrix ? components * rows : components)) {
      error(s, INVALID_VALUE); return;
    }
    const op = matrix ? (s.webgl2 ? 103 : 34) : unsigned ? 102 : integer ? 77 : 68;
    const header = matrix ? (s.webgl2 ? [components, rows, +!!args[1], count] : [components, 0, count]) : [components, count];
    invoke(s, named(op, objectData(target.program).id, target.name,
      [words(header), words(values, !integer, count, offset)]));
  }
  class WebGLRenderingContext {
    constructor(key, state) {
      if (key !== token) throw new TypeError('Illegal constructor');
      ops.op_native_webgl_metadata(this, state, 0);
      setContextRecord(this, state);
    }
    get canvas() { return context(this).canvas; }
    get drawingBufferWidth() { const s = context(this); return alive(s) ? Math.max(1, s.canvas.width) : 0; }
    get drawingBufferHeight() { const s = context(this); return alive(s) ? Math.max(1, s.canvas.height) : 0; }
    getContextAttributes() { const s = context(this); return alive(s) ? { ...s.attributes } : null; }
    isContextLost() { return !alive(context(this)); }
    getSupportedExtensions() { const s = context(this); return alive(s) ? s.owner.array(['WEBGL_debug_renderer_info', 'WEBGL_lose_context']) : null; }
    getExtension(name) {
      const s = context(this);
      if (arguments.length === 0) throw new TypeError('getExtension requires an extension name');
      name = `${name}`.replace(/[A-Z]/g, letter => String.fromCharCode(letter.charCodeAt(0) + 32));
      if (!alive(s)) return null;
      if (name === 'webgl_lose_context') return s.lossExtension ||= s.owner.lossExtension(s);
      if (name === 'webgl_debug_renderer_info') return s.debugRendererInfo ||= s.owner.debugRendererInfo();
      return null;
    }
    getError() {
      const s = context(this);
      const result = s.lost ? null : send(s, Array.from({ length: 6 }, () => command(58)));
      if (s.lossError) { s.lossError = false; return 0x9242; }
      if (result) for (const reply of result.replies) {
        const value = new DataView(reply.buffer, reply.byteOffset, reply.byteLength).getUint32(0, true);
        if (value) s.errors.add(value);
      }
      const code = s.errors.values().next().value || 0;
      s.errors.delete(code); return code;
    }
    getParameter(pname) {
      const s = context(this);
      if (arguments.length < 1) throw new TypeError('Missing parameter name');
      pname >>>= 0;
      if (!alive(s)) return null;
      if (pname === 0x9245 || pname === 0x9246) {
        if (!s.debugRendererInfo) { error(s, INVALID_ENUM); return null; }
        return parameter(s, pname === 0x9245 ? 0x1f00 : 0x1f01);
      }
      if (s.webgl2) {
        if (pname === 0x9247) return 0;
        if (pname === 0x8e25) return s.feedback;
        if (pname === 0x8c8f) return s.feedbackBuffer;
        if (pname === 0x8a28) return s.uniformBuffer;
        if (pname === 0x8caa) return s.readFramebuffer;
        if (pname === 0x806a) return s.textures3d.get(s.activeTexture) || null;
        if (pname === 0x8c1d) return s.textures2dArray.get(s.activeTexture) || null;
      }
      if (pname === 0x85b5 && s.webgl2) return s.vertexArray;
      if (s.webgl2 && (pname === 0x8f36 || pname === 0x8f37)) return s[bufferSlot(s, pname)] ?? null;
      const bindings = { 0x8894: s.arrayBuffer, 0x8895: s.elementBuffer, 0x8b8d: s.program,
        0x8ca6: s.framebuffer, 0x8ca7: s.renderbuffer, 0x8069: s.textures.get(s.activeTexture) || null,
        0x8514: s.cubes.get(s.activeTexture) || null };
      if (Object.hasOwn(bindings, pname)) return bindings[pname];
      if (pname === 0x84e0) return 0x84c0 + s.activeTexture;
      if (pname === 0x86a3) return s.owner.uintArray(0);
      if (pname === 0x9240) return s.unpackFlip;
      if (pname === 0x9241) return s.unpackPremultiply;
      if (pname === 0x9243) return s.unpackColorSpace;
      if (pname === 0x0d05) return s.packAlignment;
      if (pname === 0x0cf5) return s.unpackAlignment;
      if (pname === 0x1f03) { error(s, INVALID_ENUM); return null; }
      const value = parameter(s, pname);
      if ([0x0b93, 0x0b98, 0x8ca4, 0x8ca5].includes(pname) && value !== null) return value >>> 0;
      if (pname === 0x1f02 && typeof value === 'string') return (s.webgl2 ? 'WebGL 2.0 (' : 'WebGL 1.0 (Obscura; ') + value + ')';
      if (pname === 0x8b8c && typeof value === 'string') return (s.webgl2 ? 'WebGL GLSL ES 3.00 (' : 'WebGL GLSL ES 1.0 (') + value + ')';
      return value;
    }
    createShader(type) {
      const s = context(this); type >>>= 0;
      if (type !== 0x8b31 && type !== 0x8b30) { error(s, INVALID_ENUM); return null; }
      const shader = create(this, 'Shader', 3, [type]);
      if (shader) assignRecord(objectData(shader), { type, source: '', attachments: 0 });
      return shader;
    }
    shaderSource(shader, source) {
      const s = context(this); if (!alive(s)) return;
      const data = resource(s, shader, 'Shader'); if (!data) return;
      source = String(source); const text = encoder.encode(source);
      if (text.length > 65536) { error(s, OUT_OF_MEMORY); return; }
      if (invoke(s, append([command(4, [data.id, text.length]), text]))?.ok) data.source = source;
    }
    compileShader(shader) { const s = context(this); if (!alive(s)) return; const data = resource(s, shader, 'Shader'); if (data) invoke(s, command(5, [data.id])); }
    getShaderParameter(shader, pname) {
      const s = context(this); if (!alive(s)) return null;
      const data = resource(s, shader, 'Shader', false, true); if (!data) return null;
      if (pname === 0x8b80) return data.deleted;
      if (pname === 0x8b4f) return data.type;
      if (pname !== 0x8b81) { error(s, INVALID_ENUM); return null; }
      return !!intReply(s, command(65, [data.id, pname]));
    }
    getShaderSource(shader) { const s = context(this); if (!alive(s)) return null; return resource(s, shader, 'Shader', false, true)?.source ?? null; }
    getShaderInfoLog(shader) { return infoLog(this, shader, 'Shader', 8); }
    deleteShader(shader) { remove(this, shader, 'Shader', 7); }
    isShader(shader) { return isResource(this, shader, 'Shader'); }
    createProgram() { return create(this, 'Program', 9); }
    attachShader(program, shader) {
      const s = context(this); if (!alive(s)) return;
      const p = resource(s, program, 'Program'), sh = resource(s, shader, 'Shader'); if (!p || !sh) return;
      if (p.attached.has(shader)) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(10, [p.id, sh.id]))?.ok) { p.attached.add(shader); sh.attachments++; }
    }
    detachShader(program, shader) {
      const s = context(this); if (!alive(s)) return;
      const p = resource(s, program, 'Program'), sh = resource(s, shader, 'Shader', false, true); if (!p || !sh) return;
      if (!p.attached.has(shader)) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(11, [p.id, sh.id]))?.ok) { p.attached.delete(shader); sh.attachments--; }
    }
    getAttachedShaders(program) { const s = context(this); if (!alive(s)) return null; const p = resource(s, program, 'Program'); return p ? s.owner.array(p.attached) : null; }
    linkProgram(program) {
      const s = context(this); if (!alive(s)) return;
      const p = resource(s, program, 'Program'); if (!p) return;
      p.generation++; invoke(s, command(12, [p.id]));
    }
    validateProgram(program) {
      const s = context(this);
      if (objectData(program)?.kind !== 'Program') throw new TypeError('Expected WebGLProgram');
      if (!alive(s)) return;
      const p = resource(s, program, 'Program');
      if (p) invoke(s, command(133, [p.id]));
    }
    useProgram(program) {
      const s = context(this); if (!alive(s)) return;
      const p = resource(s, program, 'Program', true); if (p === undefined) return;
      if (invoke(s, command(16, [p?.id || 0]))?.ok) { const previous = s.program; s.program = program; collectProgram(s, previous); }
    }
    getProgramParameter(program, pname) {
      const s = context(this); if (!alive(s)) return null;
      const p = resource(s, program, 'Program', false, true); if (!p) return null;
      if (pname === 0x8b80) return p.deleted;
      if (!(s.webgl2 && (pname === 0x8a36 || pname === 0x8c7f || pname === 0x8c83)) && ![0x8b82, 0x8b83, 0x8b85, 0x8b86, 0x8b89].includes(pname)) { error(s, INVALID_ENUM); return null; }
      const value = intReply(s, command(64, [p.id, pname]));
      return pname === 0x8b82 || pname === 0x8b83 ? !!value : value;
    }
    getProgramInfoLog(program) { return infoLog(this, program, 'Program', 14); }
    deleteProgram(program) { remove(this, program, 'Program', 15); }
    isProgram(program) { return isResource(this, program, 'Program'); }
    bindAttribLocation(program, index, name) {
      const s = context(this); if (!alive(s)) return;
      const p = resource(s, program, 'Program'); name = String(name);
      if (!p || !indexValid(s, index) || !nameValid(s, name)) return;
      if (name.startsWith('gl_')) { error(s, INVALID_OPERATION); return; }
      const text = encoder.encode(name);
      invoke(s, append([command(17, [p.id, index, text.length]), text]));
    }
    getAttribLocation(program, name) { return locationQuery(this, program, name, 62); }
    getUniformLocation(program, name) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing uniform name');
      if (objectData(program)?.kind !== 'Program') throw new TypeError('Expected WebGLProgram');
      name = `${name}`;
      const location = locationQuery(this, program, name, 63); if (location < 0) return null;
      const p = objectData(program);
      return s.owner.resource('UniformLocation', { __proto__: recordPrototype, context: s, kind: 'UniformLocation', program, name, generation: p.generation, location, deleted: false });
    }
    getUniform(program, location) {
      const s = context(this);
      if (objectData(program)?.kind !== 'Program') throw new TypeError('Expected WebGLProgram');
      if (objectData(location)?.kind !== 'UniformLocation') throw new TypeError('Expected WebGLUniformLocation');
      if (!alive(s)) return null;
      const p = resource(s, program, 'Program'); if (!p) return null;
      const data = resource(s, location, 'UniformLocation'); if (!data) return null;
      if (data.program !== program || data.generation !== p.generation) { error(s, INVALID_OPERATION); return null; }
      const reply = query(s, named(91, p.id, data.name));
      if (reply?.length !== 72) return null;
      const view = new DataView(reply.buffer, reply.byteOffset, reply.byteLength);
      return numericResult(s, view, view.getUint32(0, true), view.getUint32(4, true));
    }
    getActiveAttrib(program, index) { return activeInfo(this, program, index, false); }
    getActiveUniform(program, index) { return activeInfo(this, program, index, true); }
    getShaderPrecisionFormat(shaderType, precisionType) {
      const s = context(this); if (!alive(s)) return null;
      if (![0x8b30, 0x8b31].includes(shaderType) || ![0x8df0, 0x8df1, 0x8df2, 0x8df3, 0x8df4, 0x8df5].includes(precisionType)) { error(s, INVALID_ENUM); return null; }
      const reply = query(s, command(67, [shaderType, precisionType])); if (reply?.length !== 12) return null;
      const v = new DataView(reply.buffer, reply.byteOffset, reply.byteLength);
      return s.owner.precision(v.getInt32(0, true), v.getInt32(4, true), v.getInt32(8, true));
    }
    uniform1i(location, x) { setUniform(this, arguments, 1, 'i'); }
    uniform2i(location, x, y) { setUniform(this, arguments, 2, 'i'); }
    uniform3i(location, x, y, z) { setUniform(this, arguments, 3, 'i'); }
    uniform4i(location, x, y, z, w) { setUniform(this, arguments, 4, 'i'); }
    uniform1iv(location, values) { setUniform(this, arguments, 1, 'iv'); }
    uniform2iv(location, values) { setUniform(this, arguments, 2, 'iv'); }
    uniform3iv(location, values) { setUniform(this, arguments, 3, 'iv'); }
    uniform4iv(location, values) { setUniform(this, arguments, 4, 'iv'); }
    uniform1f(location, x) { setUniform(this, arguments, 1, 'f'); }
    uniform2f(location, x, y) { setUniform(this, arguments, 2, 'f'); }
    uniform3f(location, x, y, z) { setUniform(this, arguments, 3, 'f'); }
    uniform4f(location, x, y, z, w) { setUniform(this, arguments, 4, 'f'); }
    uniform1fv(location, values) { setUniform(this, arguments, 1, 'fv'); }
    uniform2fv(location, values) { setUniform(this, arguments, 2, 'fv'); }
    uniform3fv(location, values) { setUniform(this, arguments, 3, 'fv'); }
    uniform4fv(location, values) { setUniform(this, arguments, 4, 'fv'); }
    uniformMatrix2fv(location, transpose, values) { setUniform(this, arguments, 2, 'matrix'); }
    uniformMatrix3fv(location, transpose, values) { setUniform(this, arguments, 3, 'matrix'); }
    uniformMatrix4fv(location, transpose, values) { setUniform(this, arguments, 4, 'matrix'); }
    createBuffer() { return create(this, 'Buffer', 18); }
    bindBuffer(target, buffer) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing buffer binding arguments');
      target >>>= 0;
      if (!alive(s)) return;
      const slot = bufferSlot(s, target);
      if (!slot) { error(s, INVALID_ENUM); return; }
      const b = resource(s, buffer, 'Buffer', true); if (b === undefined) return;
      // COPY bindings accept either storage class and retain the existing
      // one. A first COPY binding establishes non-element storage.
      const copy = target === 0x8f36 || target === 0x8f37;
      const kind = target === 0x8893 ? 0x8893 : 0x8892;
      if (b?.target && !copy && b.target !== kind) { error(s, INVALID_OPERATION); return; }
      if (s.webgl2 && s[slot] !== (buffer ?? null)) {
        // GLES checks transform feedback conflicts against generic bindings
        // even when the next operation does not use the binding itself.
        const bind = target === 0x8893 ? command(108, [b?.id || 0]) : command(142, [target, b?.id || 0]);
        if (!invoke(s, bind)?.ok) return;
      }
      if (b) { b.target ||= kind; b.bound = true; }
      s[slot] = buffer ?? null;
    }
    bufferData(target, input, usage) {
      const s = context(this);
      if (arguments.length < 3) throw new TypeError('Missing buffer allocation arguments');
      target >>>= 0;
      const ranged = s.webgl2 && arguments.length > 3;
      if (ranged && !isArrayBufferView(input)) throw new TypeError('Expected an ArrayBufferView');
      // The ranged overload observes the live view after offset conversion.
      const pin = !ranged && canRunConversion(usage);
      let source = null;
      try {
        if (canRunConversion(input)) source = bufferSourceBytes(input, pin);
        let size = input == null || source ? 0 : signedOffset(input);
        usage >>>= 0;
        const slice = ranged ? bufferViewRange(s, input, source, arguments) : source;
        if ((ranged && !slice) || !alive(s)) return;
        if (input == null) { error(s, INVALID_VALUE); return; }
        const validUsage = [0x88e0, 0x88e4, 0x88e8].includes(usage) ||
          (s.webgl2 && [0x88e1, 0x88e2, 0x88e5, 0x88e6, 0x88e9, 0x88ea].includes(usage));
        if (!validUsage) { error(s, INVALID_ENUM); return; }
        const b = boundBuffer(s, target); if (!b) return;
        if (slice) size = byteLength(slice);
        if (size < 0) { error(s, INVALID_VALUE); return; }
        if (size > 4194304) { error(s, OUT_OF_MEMORY); return; }
        const data = slice || bytes(size);
        const upload = target === 0x8892 || target === 0x8893
          ? command(target === 0x8892 ? 19 : 31, [b.id, size])
          : command(115, [b.id, target, size]);
        if (invoke(s, append([upload, data]))?.ok) assignRecord(b, { size, usage });
      } finally {
        if (pin && source) ops.op_native_webgl_release_buffer(source);
      }
    }
    bufferSubData(target, offset, input) {
      transferBufferRange(this, arguments, false);
    }
    getBufferParameter(target, pname) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing buffer parameter arguments');
      target >>>= 0; pname >>>= 0;
      if (!alive(s)) return null;
      const b = boundBuffer(s, target, true); if (!b) return null;
      if (pname === 0x8764) return b.size || 0;
      if (pname === 0x8765) return b.usage || 0x88e4;
      error(s, INVALID_ENUM); return null;
    }
    deleteBuffer(buffer) {
      const s = context(this);
      if (remove(this, buffer, 'Buffer', 20)) {
        if (s.arrayBuffer === buffer) s.arrayBuffer = null;
        if (s.elementBuffer === buffer) s.elementBuffer = null;
        if (s.webgl2) {
          if (s.copyReadBuffer === buffer) s.copyReadBuffer = null;
          if (s.copyWriteBuffer === buffer) s.copyWriteBuffer = null;
          if (s.feedbackBuffer === buffer) s.feedbackBuffer = null;
          if (s.uniformBuffer === buffer) s.uniformBuffer = null;
          for (const [index, bound] of s.uniformBindings) {
            if (bound === buffer) {
              s.uniformBindings.delete(index);
              s.uniformRanges.delete(index);
            }
          }
          detachFeedbackBuffer(s, buffer);
        }
        for (const attribute of s.attributesState.values()) {
          if (attribute.buffer === buffer) attribute.buffer = null;
        }
      }
    }
    isBuffer(buffer) { return isResource(this, buffer, 'Buffer'); }
    vertexAttrib1f(index, x) { attributeValue(this, index, 1, [x], arguments.length, false); }
    vertexAttrib2f(index, x, y) { attributeValue(this, index, 2, [x, y], arguments.length, false); }
    vertexAttrib3f(index, x, y, z) { attributeValue(this, index, 3, [x, y, z], arguments.length, false); }
    vertexAttrib4f(index, x, y, z, w) { attributeValue(this, index, 4, [x, y, z, w], arguments.length, false); }
    vertexAttrib1fv(index, values) { attributeValue(this, index, 1, values, arguments.length, true); }
    vertexAttrib2fv(index, values) { attributeValue(this, index, 2, values, arguments.length, true); }
    vertexAttrib3fv(index, values) { attributeValue(this, index, 3, values, arguments.length, true); }
    vertexAttrib4fv(index, values) { attributeValue(this, index, 4, values, arguments.length, true); }
    vertexAttribPointer(index, size, type, normalized, stride, offset) {
      const s = context(this);
      if (arguments.length < 6) throw new TypeError('Missing vertex attribute pointer arguments');
      index >>>= 0; size |= 0; type >>>= 0; normalized = !!normalized; stride |= 0;
      offset = signedOffset(offset);
      if (!alive(s) || !indexValid(s, index)) return;
      if (offset < 0) { error(s, INVALID_VALUE); return; }
      if (offset > 0x7fffffff || !s.arrayBuffer && offset !== 0) { error(s, INVALID_OPERATION); return; }
      const elementSize = type === 0x1406 ? 4 : type === 0x1402 || type === 0x1403 ? 2
        : type === 0x1400 || type === 0x1401 ? 1 : 0;
      if (!elementSize) { error(s, INVALID_ENUM); return; }
      if (size < 1 || size > 4 || stride < 0 || stride > 255) { error(s, INVALID_VALUE); return; }
      if (stride % elementSize || offset % elementSize) { error(s, INVALID_OPERATION); return; }
      const b = resource(s, s.arrayBuffer, 'Buffer', true); if (b === undefined) return;
      if (invoke(s, command(83, [index, b?.id || 0, size, type, +normalized, stride, offset]))?.ok)
        s.attributesState.set(index, { buffer: s.arrayBuffer || null, size, type, normalized, stride, offset });
    }
    enableVertexAttribArray(index) { attributeEnable(this, index, true, arguments.length); }
    disableVertexAttribArray(index) { attributeEnable(this, index, false, arguments.length); }
    getVertexAttrib(index, pname) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('getVertexAttrib requires an index and parameter');
      index >>>= 0; pname >>>= 0;
      if (!alive(s) || !indexValid(s, index)) return null;
      if (pname === 0x88fd && s.webgl2) return !!s.attributesState.get(index)?.integer;
      if (pname === 0x88fe && s.webgl2) return s.divisors.get(index) || 0;
      if (pname === 0x8626) {
        const reply = query(s, command(79, [index]));
        if (reply?.length !== 16) return null;
        const view = new DataView(reply.buffer, reply.byteOffset, reply.byteLength);
        return s.owner.floatArray([0, 4, 8, 12].map(offset => view.getFloat32(offset, true)));
      }
      const a = s.attributesState.get(index) || {};
      const values = { 0x8622: s.enabledAttributes.has(index), 0x8623: a.size ?? 4, 0x8624: a.stride ?? 0, 0x8625: a.type ?? 0x1406, 0x886a: a.normalized ?? false, 0x889f: a.buffer || null };
      if (Object.hasOwn(values, pname)) return values[pname];
      error(s, INVALID_ENUM); return null;
    }
    getVertexAttribOffset(index, pname) {
      const s = context(this); if (!alive(s) || !indexValid(s, index)) return 0;
      if (pname !== 0x8645) { error(s, INVALID_ENUM); return 0; }
      return s.attributesState.get(index)?.offset || 0;
    }
    drawArrays(mode, first, count) {
      const s = context(this); if (!alive(s)) return;
      mode >>>= 0; first |= 0; count |= 0;
      if (mode < 0 || mode > 6) { error(s, INVALID_ENUM); return; }
      if (first < 0 || count < 0) { error(s, INVALID_VALUE); return; }
      if (!s.program || (s.webgl2 && feedbackAlias(s))) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(23, [mode, first, count]))?.ok) damage(s);
    }
    drawElements(mode, count, type, offset) {
      drawIndexed(context(this), mode, count, type, offset, null);
    }
    clearColor(r, g, b, a) { invoke(context(this), command(69, [r, g, b, a].map(value => Math.min(1, Math.max(0, Number(value) || 0))), true)); }
    clearDepth(value) { invoke(context(this), command(71, [Math.min(1, Math.max(0, Number(value) || 0))], true)); }
    clearStencil(value) {
      const s = context(this);
      if (arguments.length < 1) throw new TypeError('Missing stencil clear value');
      value |= 0;
      invoke(s, command(87, [value]));
    }
    stencilFunc(func, reference, mask) {
      const s = context(this);
      if (arguments.length < 3) throw new TypeError('Missing stencil function arguments');
      func >>>= 0; reference |= 0; mask >>>= 0;
      invoke(s, command(88, [0x0408, func, reference, mask]));
    }
    stencilFuncSeparate(face, func, reference, mask) {
      const s = context(this);
      if (arguments.length < 4) throw new TypeError('Missing separate stencil function arguments');
      face >>>= 0; func >>>= 0; reference |= 0; mask >>>= 0;
      invoke(s, command(88, [face, func, reference, mask]));
    }
    stencilMask(mask) {
      const s = context(this);
      if (arguments.length < 1) throw new TypeError('Missing stencil mask');
      mask >>>= 0;
      invoke(s, command(89, [0x0408, mask]));
    }
    stencilMaskSeparate(face, mask) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing separate stencil mask arguments');
      face >>>= 0; mask >>>= 0;
      invoke(s, command(89, [face, mask]));
    }
    stencilOp(stencilFail, depthFail, depthPass) {
      const s = context(this);
      if (arguments.length < 3) throw new TypeError('Missing stencil operation arguments');
      stencilFail >>>= 0; depthFail >>>= 0; depthPass >>>= 0;
      invoke(s, command(90, [0x0408, stencilFail, depthFail, depthPass]));
    }
    stencilOpSeparate(face, stencilFail, depthFail, depthPass) {
      const s = context(this);
      if (arguments.length < 4) throw new TypeError('Missing separate stencil operation arguments');
      face >>>= 0; stencilFail >>>= 0; depthFail >>>= 0; depthPass >>>= 0;
      invoke(s, command(90, [face, stencilFail, depthFail, depthPass]));
    }
    clear(mask) {
      const s = context(this); if (!alive(s)) return;
      if ((mask >>> 0) & ~(0x4000 | 0x0100 | 0x0400)) { error(s, INVALID_VALUE); return; }
      if (invoke(s, command(70, [mask]))?.ok) damage(s);
    }
    viewport(x, y, width, height) { rectangle(this, 33, x, y, width, height); }
    scissor(x, y, width, height) { rectangle(this, 53, x, y, width, height); }
    enable(capability) { enable(this, capability, true, arguments.length); }
    disable(capability) { enable(this, capability, false, arguments.length); }
    isEnabled(capability) {
      const s = context(this);
      if (arguments.length < 1) throw new TypeError('Missing capability');
      capability >>>= 0;
      if (!alive(s)) return false;
      if (!capabilityValid(capability) && !(s.webgl2 && capability === 0x8c89)) { error(s, INVALID_ENUM); return false; }
      return !!parameter(s, capability);
    }
    depthFunc(value) { const s = context(this); if (value < 0x0200 || value > 0x0207) { error(s, INVALID_ENUM); return; } invoke(s, command(45, [value])); }
    depthMask(value) { invoke(context(this), command(46, [!!value])); }
    depthRange(near, far) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing depth range');
      near = toFloat(near); far = toFloat(far);
      if (near > far) { error(s, INVALID_OPERATION); return; }
      if (!finiteFloat(near) || !finiteFloat(far)) { error(s, INVALID_VALUE); return; }
      invoke(s, command(128, [near, far], true));
    }
    hint(target, mode) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing hint arguments');
      target >>>= 0; mode >>>= 0;
      if ((target !== 0x8192 && !(s.webgl2 && target === 0x8b8b)) || mode < 0x1100 || mode > 0x1102) {
        error(s, INVALID_ENUM); return;
      }
      invoke(s, command(129, [target, mode]));
    }
    lineWidth(width) {
      const s = context(this);
      if (!arguments.length) throw new TypeError('Missing line width');
      width = toFloat(width);
      if (!finiteFloat(width) || width <= 0) { error(s, INVALID_VALUE); return; }
      invoke(s, command(130, [width], true));
    }
    polygonOffset(factor, units) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing polygon offset arguments');
      factor = toFloat(factor); units = toFloat(units);
      if (!finiteFloat(factor) || !finiteFloat(units)) { error(s, INVALID_VALUE); return; }
      invoke(s, command(131, [factor, units], true));
    }
    sampleCoverage(value, invert) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing sample coverage arguments');
      value = toFloat(value);
      if (!finiteFloat(value)) { error(s, INVALID_VALUE); return; }
      invoke(s, append([command(132, [value], true), words([+!!invert])]));
    }
    colorMask(r, g, b, a) { invoke(context(this), command(54, [!!r, !!g, !!b, !!a])); }
    cullFace(value) { const s = context(this); if (![0x0404, 0x0405, 0x0408].includes(value)) { error(s, INVALID_ENUM); return; } invoke(s, command(56, [value])); }
    frontFace(value) { const s = context(this); if (![0x0900, 0x0901].includes(value)) { error(s, INVALID_ENUM); return; } invoke(s, command(57, [value])); }
    blendColor(r, g, b, a) { invoke(context(this), command(51, [r, g, b, a].map(value => Math.min(1, Math.max(0, Number(value) || 0))), true)); }
    blendFunc(source, destination) { this.blendFuncSeparate(source, destination, source, destination); }
    blendFuncSeparate(sr, dr, sa, da) {
      sr >>>= 0; dr >>>= 0; sa >>>= 0; da >>>= 0;
      const s = context(this), allowed = [0, 1, 0x0300, 0x0301, 0x0302, 0x0303, 0x0304, 0x0305, 0x0306, 0x0307, 0x0308, 0x8001, 0x8002, 0x8003, 0x8004];
      if (![sr, dr, sa, da].every(x => allowed.includes(x)) || dr === 0x0308 || da === 0x0308) { error(s, INVALID_ENUM); return; }
      if ([sr, dr].some(x => x === 0x8001 || x === 0x8002) && [sr, dr].some(x => x === 0x8003 || x === 0x8004)) { error(s, INVALID_OPERATION); return; }
      invoke(s, command(49, [sr, dr, sa, da]));
    }
    blendEquation(value) { this.blendEquationSeparate(value, value); }
    blendEquationSeparate(rgb, alpha) {
      const s = context(this); if (![rgb, alpha].every(x => [0x8006, 0x800a, 0x800b].includes(x))) { error(s, INVALID_ENUM); return; }
      invoke(s, command(50, [rgb, alpha]));
    }
    pixelStorei(pname, value) {
      const s = context(this); if (!alive(s)) return;
      if (pname === 0x9240) s.unpackFlip = !!value;
      else if (pname === 0x9241) s.unpackPremultiply = !!value;
      else if (pname === 0x9243 && [0, 0x9244].includes(value)) s.unpackColorSpace = value;
      else if ([0x0d05, 0x0cf5].includes(pname) && [1, 2, 4, 8].includes(value)) s[pname === 0x0d05 ? 'packAlignment' : 'unpackAlignment'] = value;
      else if (s.webgl2 && [0x0cf2, 0x0cf3, 0x0cf4, 0x806d, 0x806e, 0x0d02, 0x0d03, 0x0d04].includes(pname)) {
        value |= 0;
        if (value < 0) error(s, INVALID_VALUE);
        else s.pixelStore.set(pname, value);
      }
      else error(s, [0x9243, 0x0d05, 0x0cf5].includes(pname) ? INVALID_VALUE : INVALID_ENUM);
    }
    createTexture() { return create(this, 'Texture', 24); }
    activeTexture(value) {
      const s = context(this); if (!alive(s)) return;
      if (!Number.isInteger(value) || value < 0x84c0 || value >= 0x84c0 + s.maxTextureUnits) { error(s, INVALID_ENUM); return; }
      s.activeTexture = value - 0x84c0;
    }
    bindTexture(target, texture) {
      const s = context(this); if (!alive(s)) return;
      target >>>= 0;
      const cube = target === 0x8513;
      const is3d = s.webgl2 && (target === 0x806f || target === 0x8c1a);
      if (!cube && target !== 0x0de1 && !is3d) { error(s, INVALID_ENUM); return; }
      const t = resource(s, texture, 'Texture', true); if (t === undefined) return;
      if (t?.bound && t.target !== target) { error(s, INVALID_OPERATION); return; }
      const cmd = is3d
        ? command(146, [s.activeTexture, target, t?.id || 0])
        : command(cube ? 94 : 25, [s.activeTexture, t?.id || 0]);
      if (invoke(s, cmd)?.ok) {
        const map = target === 0x806f ? s.textures3d : target === 0x8c1a ? s.textures2dArray : cube ? s.cubes : s.textures;
        map.set(s.activeTexture, texture);
        if (t) { t.bound = true; t.target = target; }
      }
    }
    texParameteri(target, pname, value) {
      const s = context(this); if (!alive(s)) return;
      target >>>= 0; pname >>>= 0; value |= 0;
      const is3d = s.webgl2 && (target === 0x806f || target === 0x8c1a);
      const gl2Param = s.webgl2 && (pname === 0x8072 || (pname >= 0x813a && pname <= 0x813d) || pname === 0x884c || pname === 0x884d);
      if ((target !== 0x0de1 && target !== 0x8513 && !is3d) || (![0x2800, 0x2801, 0x2802, 0x2803].includes(pname) && !gl2Param)) { error(s, INVALID_ENUM); return; }
      const map = target === 0x806f ? s.textures3d : target === 0x8c1a ? s.textures2dArray : target === 0x8513 ? s.cubes : s.textures;
      const t = resource(s, map.get(s.activeTexture), 'Texture'); if (!t) return;
      const cmd = is3d || gl2Param
        ? command(147, [s.activeTexture, target, pname, value])
        : command(target === 0x8513 ? 95 : 27, [s.activeTexture, pname, value]);
      if (invoke(s, cmd)?.ok) (t.parameters ||= new Map()).set(pname, value);
    }
    texParameterf(target, pname, value) { this.texParameteri(target, pname, value | 0); }
    getTexParameter(target, pname) {
      const s = context(this); if (!alive(s)) return null;
      target >>>= 0; pname >>>= 0;
      const is3d = s.webgl2 && (target === 0x806f || target === 0x8c1a);
      const gl2Param = s.webgl2 && (pname === 0x8072 || (pname >= 0x813a && pname <= 0x813d) || pname === 0x884c || pname === 0x884d || pname === 0x912f || pname === 0x82df);
      if ((target !== 0x0de1 && target !== 0x8513 && !is3d) || (![0x2800, 0x2801, 0x2802, 0x2803].includes(pname) && !gl2Param)) { error(s, INVALID_ENUM); return null; }
      const map = target === 0x806f ? s.textures3d : target === 0x8c1a ? s.textures2dArray : target === 0x8513 ? s.cubes : s.textures;
      const t = resource(s, map.get(s.activeTexture), 'Texture'); if (!t) return null;
      if (pname === 0x912f) return !!t.immutable;
      if (pname === 0x82df) return t.immutable ? (t.levels || 0) : 0;
      return t.parameters?.get(pname) ?? ({ 0x2800: 0x2601, 0x2801: 0x2702, 0x2802: 0x2901, 0x2803: 0x2901, 0x8072: 0x2901, 0x813c: 0, 0x813d: 1000, 0x884c: 0, 0x884d: 0x0203 })[pname] ?? null;
    }
    copyTexImage2D(target, level, internalFormat, x, y, width, height, border) {
      copyTexture(this, arguments, false);
    }
    copyTexSubImage2D(target, level, xoffset, yoffset, x, y, width, height) {
      copyTexture(this, arguments, true);
    }
    texImage2D(target, level, internalFormat, format, type, source) {
      textureUpload(this, false, Array.from(arguments));
    }
    texSubImage2D(target, level, x, y, format, type, source) { textureUpload(this, true, Array.from(arguments)); }
    generateMipmap(target) {
      const s = context(this); if (!alive(s)) return;
      target >>>= 0;
      if (target !== 0x0de1) { error(s, INVALID_ENUM); return; }
      if (!resource(s, s.textures.get(s.activeTexture), 'Texture')) return;
      invoke(s, command(75, [s.activeTexture]));
    }
    deleteTexture(texture) {
      const s = context(this);
      if (!remove(this, texture, 'Texture', 28)) return;
      for (const bindings of [s.textures, s.cubes, s.textures3d, s.textures2dArray]) {
        if (!bindings) continue;
        for (const [unit, bound] of bindings) if (bound === texture) bindings.set(unit, null);
      }
      const framebuffer = objectData(s.framebuffer);
      if (framebuffer?.colorAttachment === texture) framebuffer.colorAttachment = null;
    }
    isTexture(texture) { return isResource(this, texture, 'Texture'); }
    createFramebuffer() { return create(this, 'Framebuffer', 35); }
    bindFramebuffer(target, framebuffer) {
      const s = context(this); if (!alive(s)) return;
      target >>>= 0;
      const isGl2Target = s.webgl2 && (target === 0x8ca8 || target === 0x8ca9);
      if (target !== 0x8d40 && !isGl2Target) { error(s, INVALID_ENUM); return; }
      const f = resource(s, framebuffer, 'Framebuffer', true); if (f === undefined) return;
      const cmd = isGl2Target ? command(144, [target, f?.id || 0]) : command(36, [f?.id || 0]);
      if (invoke(s, cmd)?.ok) {
        if (target === 0x8d40 || target === 0x8ca9) s.framebuffer = framebuffer;
        if (target === 0x8d40 || target === 0x8ca8) s.readFramebuffer = framebuffer;
        if (f) f.bound = true;
      }
    }
    framebufferTexture2D(target, attachment, textarget, texture, level) {
      const s = context(this); if (!alive(s)) return;
      target >>>= 0; attachment >>>= 0; textarget >>>= 0; level |= 0;
      const validTarget = target === 0x8d40 || (s.webgl2 && (target === 0x8ca8 || target === 0x8ca9));
      const validTextarget = textarget === 0x0de1 || (s.webgl2 && textarget >= 0x8515 && textarget <= 0x851a);
      const validAttachment = attachment === 0x8ce0 || (s.webgl2 && (
        (attachment >= 0x8ce0 && attachment <= 0x8cef) ||
        attachment === 0x8d00 || attachment === 0x8d20 || attachment === 0x821a
      ));
      if (!validTarget || !validAttachment || !validTextarget) { error(s, INVALID_ENUM); return; }
      if (level < 0 || (!s.webgl2 && level !== 0) || level > 12) { error(s, INVALID_VALUE); return; }
      const boundFb = target === 0x8ca8 ? s.readFramebuffer : s.framebuffer;
      if (!boundFb) { error(s, INVALID_OPERATION); return; }
      const t = resource(s, texture, 'Texture', true); if (t === undefined) return;
      const useGl2 = s.webgl2 && (target !== 0x8d40 || attachment !== 0x8ce0 || textarget !== 0x0de1 || level !== 0);
      const cmd = useGl2
        ? command(160, [target, attachment, textarget, t?.id || 0, level])
        : command(37, [t?.id || 0]);
      if (invoke(s, cmd)?.ok && attachment === 0x8ce0) objectData(boundFb).colorAttachment = texture;
    }
    checkFramebufferStatus(target) {
      const s = context(this);
      if (s.lost) return 0x8cdd;
      target >>>= 0;
      if (target !== 0x8d40 && !(s.webgl2 && (target === 0x8ca8 || target === 0x8ca9))) { error(s, INVALID_ENUM); return 0; }
      return intReply(s, command(38), 0x8cdd);
    }
    getFramebufferAttachmentParameter(target, attachment, pname) {
      const s = context(this);
      if (arguments.length < 3) throw new TypeError('Missing framebuffer attachment query arguments');
      target >>>= 0; attachment >>>= 0; pname >>>= 0;
      if (!alive(s)) return null;
      if (target !== 0x8d40) { error(s, INVALID_ENUM); return null; }
      const response = invoke(s, command(80, [attachment, pname]));
      const reply = response?.replies[0];
      if (!response?.ok || reply?.length !== 4) return null;
      const value = new DataView(reply.buffer, reply.byteOffset, 4).getUint32(0, true);
      if (pname !== 0x8cd1) return value;
      if (!value) return null;
      const framebuffer = objectData(s.framebuffer);
      const object = framebuffer?.[attachmentProperty(attachment)];
      return objectData(object)?.id === value ? object : null;
    }
    deleteFramebuffer(framebuffer) {
      const s = context(this);
      if (!remove(this, framebuffer, 'Framebuffer', 39)) return;
      const data = objectData(framebuffer);
      data.colorAttachment = null; data.depthAttachment = null;
      data.stencilAttachment = null; data.depthStencilAttachment = null;
      if (s.framebuffer === framebuffer) s.framebuffer = null;
      if (s.readFramebuffer === framebuffer) s.readFramebuffer = null;
    }
    isFramebuffer(framebuffer) { return isResource(this, framebuffer, 'Framebuffer'); }
    createRenderbuffer() { return create(this, 'Renderbuffer', 40); }
    bindRenderbuffer(target, renderbuffer) {
      const s = context(this); if (!alive(s)) return;
      if (target !== 0x8d41) { error(s, INVALID_ENUM); return; }
      const r = resource(s, renderbuffer, 'Renderbuffer', true); if (r !== undefined) { s.renderbuffer = renderbuffer; if (r) r.bound = true; }
    }
    getRenderbufferParameter(target, pname) {
      const s = context(this);
      if (arguments.length < 2) throw new TypeError('Missing renderbuffer query arguments');
      target >>>= 0; pname >>>= 0;
      if (!alive(s)) return null;
      if (target !== 0x8d41) { error(s, INVALID_ENUM); return null; }
      const renderbuffer = resource(s, s.renderbuffer, 'Renderbuffer'); if (!renderbuffer) return null;
      const response = invoke(s, command(82, [renderbuffer.id, pname]));
      const reply = response?.replies[0];
      return response?.ok && reply?.length === 4
        ? new DataView(reply.buffer, reply.byteOffset, 4).getUint32(0, true) : null;
    }
    renderbufferStorage(target, format, width, height) {
      const s = context(this);
      if (arguments.length < 4) throw new TypeError('Missing renderbuffer storage arguments');
      target >>>= 0; format >>>= 0; width |= 0; height |= 0;
      if (!alive(s)) return;
      const gl2RbFormats = [0x8051, 0x8058, 0x8059, 0x81a6, 0x8229, 0x822b, 0x822d, 0x822e, 0x822f, 0x8230, 0x8814, 0x881a, 0x88f0, 0x8c43, 0x8cac, 0x8cad];
      if (target !== 0x8d41 || (![0x81a5, 0x8056, 0x8d62, 0x8057, 0x8d48, 0x84f9].includes(format) && !(s.webgl2 && gl2RbFormats.includes(format)))) { error(s, INVALID_ENUM); return; }
      if (width < 0 || height < 0 || width > 4096 || height > 4096) { error(s, INVALID_VALUE); return; }
      if (width * height * 4 > 67108864) { error(s, OUT_OF_MEMORY); return; }
      const r = resource(s, s.renderbuffer, 'Renderbuffer'); if (!r) return;
      if (invoke(s, command(84, [r.id, format, width, height]))?.ok) assignRecord(r, { width, height, format });
    }
    framebufferRenderbuffer(target, attachment, renderbufferTarget, renderbuffer) {
      const s = context(this);
      if (arguments.length < 4) throw new TypeError('Missing framebuffer renderbuffer arguments');
      target >>>= 0; attachment >>>= 0; renderbufferTarget >>>= 0;
      if (renderbuffer != null && objectData(renderbuffer)?.kind !== 'Renderbuffer') throw new TypeError('Expected WebGLRenderbuffer');
      if (!alive(s)) return;
      const property = attachmentProperty(attachment);
      if (target !== 0x8d40 || !property || renderbufferTarget !== 0x8d41) { error(s, INVALID_ENUM); return; }
      if (!s.framebuffer) { error(s, INVALID_OPERATION); return; }
      const r = resource(s, renderbuffer, 'Renderbuffer', true); if (r === undefined) return;
      if (invoke(s, command(85, [attachment, r?.id || 0]))?.ok)
        objectData(s.framebuffer)[property] = renderbuffer ?? null;
    }
    deleteRenderbuffer(renderbuffer) {
      const s = context(this);
      if (!remove(this, renderbuffer, 'Renderbuffer', 43)) return;
      if (s.renderbuffer === renderbuffer) s.renderbuffer = null;
      const framebuffer = objectData(s.framebuffer);
      if (framebuffer?.colorAttachment === renderbuffer) framebuffer.colorAttachment = null;
      if (framebuffer?.depthAttachment === renderbuffer) framebuffer.depthAttachment = null;
      if (framebuffer?.stencilAttachment === renderbuffer) framebuffer.stencilAttachment = null;
      if (framebuffer?.depthStencilAttachment === renderbuffer) framebuffer.depthStencilAttachment = null;
    }
    isRenderbuffer(renderbuffer) { return isResource(this, renderbuffer, 'Renderbuffer'); }
    readPixels(x, y, width, height, format, type, pixels) {
      const s = context(this);
      if (arguments.length < 7) throw new TypeError('Missing pixel readback arguments');
      x |= 0; y |= 0; width |= 0; height |= 0; format >>>= 0; type >>>= 0;
      if (pixels != null && !isArrayBufferView(pixels)) throw new TypeError('Expected an ArrayBufferView');
      if (!alive(s)) return;
      if (format !== constants.RGBA || type !== constants.UNSIGNED_BYTE) {
        const validFormat = format === constants.ALPHA || format === constants.RGB || format === constants.RGBA;
        const validType = type === constants.UNSIGNED_BYTE || type === constants.UNSIGNED_SHORT_5_6_5 ||
          type === constants.UNSIGNED_SHORT_4_4_4_4 || type === constants.UNSIGNED_SHORT_5_5_5_1;
        error(s, validFormat && validType ? INVALID_OPERATION : INVALID_ENUM);
        return;
      }
      if (pixels == null || width < 0 || height < 0) { error(s, INVALID_VALUE); return; }
      const kind = typedArrayKind(pixels);
      if (kind !== 'Uint8Array' && kind !== 'Uint8ClampedArray') { error(s, INVALID_OPERATION); return; }
      const row = width * 4, stride = Math.ceil(row / s.packAlignment) * s.packAlignment;
      const length = byteLength(pixels);
      if (length < (height ? stride * (height - 1) + row : 0)) { error(s, INVALID_OPERATION); return; }
      if (width > 4096 || height > 4096) { error(s, INVALID_VALUE); return; }
      // Even a fully clipped read must validate the framebuffer. The helper
      // returns tight rows, including placeholders for out-of-bounds pixels.
      const response = invoke(s, command(74, [x, y, width, height]));
      const source = response?.replies[0];
      if (!response?.ok || !source || byteLength(source) !== width * height * 4) return;
      const attachment = s.framebuffer && objectData(objectData(s.framebuffer).colorAttachment);
      // The native operation validated these dimensions against the owning canvas.
      const w = s.framebuffer ? attachment?.width ?? 0 : readUint32(response.header, 4, true);
      const h = s.framebuffer ? attachment?.height ?? 0 : readUint32(response.header, 8, true);
      const left = x < 0 ? -x : 0, right = x + width > w ? w - x : width;
      const first = y < 0 ? -y : 0, end = y + height > h ? h - y : height;
      if (right <= left || end <= first) return;
      const destination = new BufferBytes(byteBuffer(pixels), byteOffset(pixels), length);
      for (let i = first; i < end; i++) {
        const slice = new BufferBytes(byteBuffer(source), byteOffset(source) + i * row + left * 4, (right - left) * 4);
        setBytes(destination, slice, i * stride + left * 4);
      }
    }
    flush() { invoke(context(this), command(100)); }
    finish() { invoke(context(this), command(101)); }
    _resizeFromCanvas() {
      const s = context(this); if (s.lost) return;
      try { if (!ops.op_native_webgl_resize(s.node, s.frameId)) lose(s); } catch (_) { lose(s); }
      damage(s);
    }
    _snapshotForCanvas() {
      const s = context(this); if (!alive(s)) return null;
      const source = query(s, command(59)); if (!source?.length) return null;
      const width = Math.max(1, s.canvas.width), height = Math.max(1, s.canvas.height), stride = width * 4;
      const data = bytes(source.length);
      for (let row = 0; row < height; row++) data.set(source.subarray(row * stride, (row + 1) * stride), (height - 1 - row) * stride);
      if (s.attributes.premultipliedAlpha) for (let offset = 0; offset < data.length; offset += 4) {
        const alpha = data[offset + 3];
        for (let channel = 0; channel < 3; channel++) data[offset + channel] = alpha ? Math.min(255, Math.round(data[offset + channel] * 255 / alpha)) : 0;
      }
      return { _w: s.canvas.width, _h: s.canvas.height, _buf: data };
    }
  }
  function isResource(gl, object, kind) { const s = context(gl), data = objectData(object); return alive(s) && sameContext(s, data) && data.kind === kind && (!data.deleted || retained(data)) && (!['Buffer', 'Texture', 'Framebuffer', 'Renderbuffer'].includes(kind) || !!data.bound); }
  function infoLog(gl, object, kind, op) {
    const s = context(gl); if (!alive(s)) return null;
    const r = resource(s, object, kind, false, true); if (!r) return null;
    const reply = query(s, command(op, [r.id])); if (reply?.length !== 4104) return null;
    const length = new DataView(reply.buffer, reply.byteOffset, reply.byteLength).getUint32(4, true);
    return decoder.decode(reply.subarray(8, 8 + length));
  }
  function locationQuery(gl, program, name, op) {
    const s = context(gl); if (!alive(s)) return -1;
    const p = resource(s, program, 'Program'); name = String(name);
    if (!p || !nameValid(s, name)) return -1;
    if (op === 62 && name.startsWith('gl_')) return -1;
    return intReply(s, named(op, p.id, name), -1);
  }
  function activeInfo(gl, program, index, uniform, feedback = false) {
    const s = context(gl); if (!alive(s)) return null;
    const p = resource(s, program, 'Program'); if (!p) return null;
    if (index < 0 || !Number.isInteger(index)) { error(s, INVALID_VALUE); return null; }
    const reply = query(s, feedback ? command(127, [p.id, index]) : command(66, [p.id, index, +uniform])); if (reply?.length !== 268) return null;
    const view = new DataView(reply.buffer, reply.byteOffset, reply.byteLength), length = view.getUint32(8, true);
    return s.owner.activeInfo(view.getInt32(0, true), view.getUint32(4, true), decoder.decode(reply.subarray(12, 12 + length)));
  }
  function attributeEnable(gl, index, enabled, argumentCount) {
    const s = context(gl);
    if (argumentCount < 1) throw new TypeError('Missing vertex attribute index');
    index >>>= 0;
    if (!alive(s) || !indexValid(s, index)) return;
    if (invoke(s, command(22, [index, +enabled]))?.ok) { if (enabled) s.enabledAttributes.add(index); else s.enabledAttributes.delete(index); }
  }
  function rectangle(gl, op, x, y, width, height) {
    const s = context(gl); if (!alive(s)) return;
    if (width < 0 || height < 0 || width > 0x7fffffff || height > 0x7fffffff) { error(s, INVALID_VALUE); return; }
    invoke(s, command(op, [x | 0, y | 0, width, height]));
  }
  function capabilityValid(capability) {
    switch (capability) {
      case 0x0b71: case 0x0be2: case 0x0c11: case 0x0b44: case 0x0b90:
      case 0x0bd0: case 0x8037: case 0x809e: case 0x80a0: return true;
      default: return false;
    }
  }
  function enable(gl, capability, enabled, argumentCount) {
    const s = context(gl);
    if (argumentCount < 1) throw new TypeError('Missing capability');
    capability >>>= 0;
    if (!alive(s)) return;
    if (!capabilityValid(capability) && !(s.webgl2 && capability === 0x8c89)) { error(s, INVALID_ENUM); return; }
    invoke(s, command(86, [capability, +enabled]));
  }
  function attachmentProperty(attachment) {
    switch (attachment) {
      case 0x8ce0: return 'colorAttachment';
      case 0x8d00: return 'depthAttachment';
      case 0x8d20: return 'stencilAttachment';
      case 0x821a: return 'depthStencilAttachment';
      default: return null;
    }
  }
  function imagePixels(s, image, canvas, imageData) {
    if (canvas || imageData) {
      const offscreen = canvas && _getOffscreenCanvas(image);
      if (canvas && !offscreen && _nodeDocumentOf(image) !== globalThis.document) { error(s, INVALID_OPERATION); return null; }
      const width = offscreen ? offscreen.width : canvas ? _canvasDimension(image, 'width', 300) : imageData.width;
      const height = offscreen ? offscreen.height : canvas ? _canvasDimension(image, 'height', 150) : imageData.height;
      if (!Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0) {
        error(s, canvas && !offscreen && getContextRecord(image._ctx) ? INVALID_OPERATION : INVALID_VALUE); return null;
      }
      const size = width * height * 4;
      if (width > 4096 || height > 4096 || size > 8388608) { error(s, OUT_OF_MEMORY); return null; }
      let pixels;
      if (canvas) {
        const ctx = offscreen ? offscreen.context : image._ctx;
        if (!ctx) return { width, height, data: bytes(size) };
        const source = getContextRecord(ctx);
        if (source) {
          if (source.canvas !== image) { error(s, INVALID_OPERATION); return null; }
          const data = query(source, command(59));
          if (!data || byteLength(data) !== size) { error(s, INVALID_OPERATION); return null; }
          return { width, height, data, bottomUp: true, premultiplied: source.attributes.premultipliedAlpha };
        }
        if (ctx.canvas !== image || ctx._w !== width || ctx._h !== height) { error(s, INVALID_OPERATION); return null; }
        pixels = ctx._buf;
      } else pixels = imageData.data;
      const kind = typedArrayKind(pixels);
      if ((kind !== 'Uint8ClampedArray' && kind !== 'Uint8Array') || byteLength(pixels) !== size) {
        error(s, INVALID_VALUE); return null;
      }
      return { width, height, data: new BufferBytes(byteBuffer(pixels), byteOffset(pixels), size) };
    }
    if (_nodeDocumentOf(image) !== globalThis.document) { error(s, INVALID_OPERATION); return null; }
    const result = ops.op_canvas_image_pixels(image._nid, _realmFrameId);
    if (!result || result.length < 8) { error(s, INVALID_VALUE); return null; }
    const header = new DataView(result.buffer, result.byteOffset, result.byteLength);
    const width = header.getUint32(0, true), height = header.getUint32(4, true);
    if (width === 0xffffffff) {
      if (height === 1) throw new DOMException('The image is not origin-clean.', 'SecurityError');
      error(s, height === 3 ? OUT_OF_MEMORY : INVALID_VALUE); return null;
    }
    if (width > 4096 || height > 4096 || width * height * 4 > 8388608 || result.length !== 8 + width * height * 4) {
      error(s, OUT_OF_MEMORY); return null;
    }
    return { width, height, data: new BufferBytes(byteBuffer(result), byteOffset(result) + 8, width * height * 4) };
  }
  function copyTexture(gl, args, sub) {
    const s = context(gl);
    if (args.length < 8) throw new TypeError('Missing texture copy arguments');
    const target = args[0] >>> 0, level = args[1] | 0;
    const format = sub ? 0x1908 : args[2] >>> 0;
    const dx = sub ? args[2] | 0 : 0, dy = sub ? args[3] | 0 : 0;
    const i = sub ? 4 : 3, x = args[i] | 0, y = args[i+1] | 0;
    const width = args[i+2] | 0, height = args[i+3] | 0, border = sub ? 0 : args[7] | 0;
    if (!alive(s)) return;
    if (target !== 0x0de1 || format !== 0x1908) { error(s, INVALID_ENUM); return; }
    if (level || border || dx < 0 || dy < 0 || width < 0 || height < 0 || width > 4096 || height > 4096) {
      error(s, INVALID_VALUE); return;
    }
    const t = resource(s, s.textures.get(s.activeTexture), 'Texture');
    if (!t) return;
    if (sub && t.width === undefined) { error(s, INVALID_OPERATION); return; }
    if (sub && (dx+width > t.width || dy+height > t.height)) { error(s, INVALID_VALUE); return; }
    const copy = sub ? [s.activeTexture,x,y,1,dx,dy,width,height] : [s.activeTexture,x,y,0,width,height];
    if (invoke(s, command(134, copy))?.ok && !sub) assignRecord(t, {width, height, type:0x1401});
  }
  function textureFormat(format) {
    return format >= 0x1906 && format <= 0x190a;
  }
  function webgl2BytesPerTexel(format, type) {
    const components = format === 0x1903 || format === 0x8d94 || format === 0x1906 || format === 0x1909 || format === 0x1902 ? 1
      : format === 0x8227 || format === 0x8228 || format === 0x190a || format === 0x84f9 ? 2
      : format === 0x1907 || format === 0x8d98 || format === 0x8c40 ? 3
      : format === 0x1908 || format === 0x8d99 ? 4 : 0;
    if (!components) return 0;
    if (type === 0x8033 || type === 0x8034 || type === 0x8363) return 2;
    if (type === 0x8368 || type === 0x8c3b || type === 0x8c3e || type === 0x84fa) return 4;
    if (type === 0x8dad) return 8;
    if (type === 0x1400 || type === 0x1401) return components;
    if (type === 0x1402 || type === 0x1403 || type === 0x140b) return components * 2;
    if (type === 0x1404 || type === 0x1405 || type === 0x1406) return components * 4;
    return 0;
  }
  function packTightTextureBytes(s, pixels, srcOffset, width, height, depth, bpt) {
    if (pixels == null) return null;
    if (!isArrayBufferView(pixels)) throw new TypeError('Expected an ArrayBufferView');
    const raw = bufferSourceBytes(pixels);
    const elemSize = pixels.BYTES_PER_ELEMENT || 1;
    const byteStart = (srcOffset || 0) * elemSize;
    if (byteStart < 0 || byteStart > byteLength(raw)) { error(s, INVALID_VALUE); return undefined; }
    const avail = new BufferBytes(byteBuffer(raw), byteOffset(raw) + byteStart, byteLength(raw) - byteStart);
    const rowBytes = width * bpt;
    const stride = Math.ceil(rowBytes / s.unpackAlignment) * s.unpackAlignment;
    const sliceRows = height;
    const totalRows = sliceRows * depth;
    const needed = totalRows ? stride * (totalRows - 1) + rowBytes : 0;
    if (byteLength(avail) < needed) { error(s, INVALID_OPERATION); return undefined; }
    const tightSize = rowBytes * totalRows;
    if (stride === rowBytes && !s.unpackFlip) {
      return byteLength(avail) === tightSize ? avail : new BufferBytes(byteBuffer(avail), byteOffset(avail), tightSize);
    }
    const out = bytes(tightSize);
    for (let z = 0; z < depth; z++) {
      for (let r = 0; r < height; r++) {
        const dstRow = s.unpackFlip ? (height - 1 - r) : r;
        const srcPos = (z * height + r) * stride;
        const dstPos = (z * height + dstRow) * rowBytes;
        setBytes(out, new BufferBytes(byteBuffer(avail), byteOffset(avail) + srcPos, rowBytes), dstPos);
      }
    }
    return out;
  }
  function uploadTexture2DWebGL2(s, sub, target, level, internalFormat, x, y, width, height, border, format, type, pixels, srcOffset) {
    const cube = target >= 0x8515 && target <= 0x851a;
    if (!cube && target !== 0x0de1) { error(s, INVALID_ENUM); return; }
    if (level < 0 || level > 12 || border !== 0 || width < 0 || height < 0 || width > 4096 || height > 4096) { error(s, INVALID_VALUE); return; }
    const bpt = webgl2BytesPerTexel(format, type);
    if (!bpt) { error(s, INVALID_ENUM); return; }
    const t = resource(s, (cube ? s.cubes : s.textures).get(s.activeTexture), 'Texture'); if (!t) return;
    let data;
    const isDomImage = pixels != null && !isArrayBufferView(pixels) && (
      _canvasHas(pixels) || !!_getOffscreenCanvas(pixels) || !!_getCanvasImageData(pixels) || pixels instanceof HTMLImageElement
    );
    if (isDomImage) {
      const canvas = _canvasHas(pixels) || !!_getOffscreenCanvas(pixels);
      const imageData = _getCanvasImageData(pixels);
      const image = imagePixels(s, pixels, canvas, imageData);
      if (!image) return;
      width = image.width; height = image.height;
      data = packTightTextureBytes(s, image.data, 0, width, height, 1, 4);
    } else {
      data = packTightTextureBytes(s, pixels, srcOffset, width, height, 1, bpt);
    }
    if (data === undefined) return;
    if (sub && data === null) { error(s, INVALID_VALUE); return; }
    const rowBytes = width * bpt;
    const totalBytes = rowBytes * height;
    if (!sub && data === null) {
      if (invoke(s, command(157, [s.activeTexture, target, level, internalFormat, width, height, format, type, 0]))?.ok && level === 0) {
        if (cube) (t.faces ||= new Map()).set(target, { width, height, type });
        else assignRecord(t, { width, height, type });
      }
      return;
    }
    if (totalBytes <= 4194304) {
      const cmd = sub
        ? append([command(158, [s.activeTexture, target, level, x, y, width, height, format, type, totalBytes]), data])
        : append([command(157, [s.activeTexture, target, level, internalFormat, width, height, format, type, 1, totalBytes]), data]);
      if (invoke(s, cmd)?.ok && !sub && level === 0) {
        if (cube) (t.faces ||= new Map()).set(target, { width, height, type });
        else assignRecord(t, { width, height, type });
      }
      return;
    }
    if (!sub) {
      if (!invoke(s, command(157, [s.activeTexture, target, level, internalFormat, width, height, format, type, 0]))?.ok) return;
      if (level === 0) {
        if (cube) (t.faces ||= new Map()).set(target, { width, height, type });
        else assignRecord(t, { width, height, type });
      }
    }
    const rowsPerUpload = Math.max(1, (4194304 / Math.max(1, rowBytes)) | 0);
    const buf = byteBuffer(data), off = byteOffset(data);
    for (let firstRow = 0; firstRow < height; firstRow += rowsPerUpload) {
      const rows = Math.min(rowsPerUpload, height - firstRow);
      const chunkBytes = rows * rowBytes;
      const chunk = new BufferBytes(buf, off + firstRow * rowBytes, chunkBytes);
      if (!invoke(s, append([command(158, [s.activeTexture, target, level, x, y + firstRow, width, rows, format, type, chunkBytes]), chunk]))?.ok) return;
    }
  }
  function textureUpload(gl, sub, args) {
    const s = context(gl);
    const imageOverload = args.length === (sub ? 7 : 6);
    if (!imageOverload && args.length < 9) throw new TypeError('Invalid texture upload arguments');
    let target, level, internalFormat, width, height, border = 0, format, type, pixels, x = 0, y = 0, srcOffset = 0;
    if (imageOverload) {
      if (sub) [target, level, x, y, format, type, pixels] = args;
      else [target, level, internalFormat, format, type, pixels] = args;
    } else if (sub) [target, level, x, y, width, height, format, type, pixels, srcOffset] = args;
    else [target, level, internalFormat, width, height, border, format, type, pixels, srcOffset] = args;
    target >>>= 0; level |= 0;
    if (sub) { x |= 0; y |= 0; } else internalFormat >>>= 0;
    if (!imageOverload) { width |= 0; height |= 0; border |= 0; }
    format >>>= 0; type >>>= 0;
    srcOffset = srcOffset ? (srcOffset >>> 0) : 0;
    if (s.webgl2 && imageOverload && !sub && internalFormat === 0x8058 && format === 0x1908) {
      internalFormat = 0x1908;
    }
    if (s.webgl2 && !imageOverload && (
      level !== 0 || format !== 0x1908 || type !== 0x1401 || (!sub && internalFormat !== 0x1908) || srcOffset !== 0
    )) {
      if (!alive(s)) return;
      uploadTexture2DWebGL2(s, sub, target, level, internalFormat, x, y, width, height, border, format, type, pixels, srcOffset);
      return;
    }
    const canvas = imageOverload && (_canvasHas(pixels) || !!_getOffscreenCanvas(pixels));
    const imageData = imageOverload && _getCanvasImageData(pixels);
    const video = imageOverload && pixels instanceof HTMLVideoElement;
    if (imageOverload) {
      if (!canvas && !imageData && ((!video && !(pixels instanceof HTMLImageElement)) || _cache.get(pixels._nid) !== pixels)) {
        throw new TypeError('Expected ImageData or an image, video or canvas from this document');
      }
    } else if (pixels != null && !isArrayBufferView(pixels)) throw new TypeError('Expected an ArrayBufferView');
    if (!alive(s)) return;
    // A video is a valid source, but the media element has no decoded frame yet.
    if (video) { error(s, INVALID_VALUE); return; }
    const cube = target >= 0x8515 && target <= 0x851a;
    const packed = type === 0x8033 || type === 0x8034;
    if ((!cube && target !== 0x0de1) || !textureFormat(format) || (!packed && type !== 0x1401)) {
      error(s, INVALID_ENUM); return;
    }
    if (!sub && !textureFormat(internalFormat)) { error(s, INVALID_VALUE); return; }
    if (!sub && internalFormat !== format) { error(s, INVALID_OPERATION); return; }
    if (format !== 0x1908) { error(s, INVALID_ENUM); return; }
    if (level !== 0 || border !== 0 || sub && pixels == null) { error(s, INVALID_VALUE); return; }
    const t = resource(s, (cube ? s.cubes : s.textures).get(s.activeTexture), 'Texture'); if (!t) return;
    let image;
    if (imageOverload) {
      image = imagePixels(s, pixels, canvas, imageData); if (!image) return;
      width = image.width; height = image.height;
    }
    if (width < 0 || height < 0 || width > 4096 || height > 4096) { error(s, INVALID_VALUE); return; }
    if (cube && !sub && width !== height) { error(s, INVALID_VALUE); return; }
    const storage = cube ? t.faces?.get(target) : t;
    if (sub) {
      if (storage?.width === undefined || (!s.webgl2 && storage.type !== type)) { error(s, INVALID_OPERATION); return; }
      if (x < 0 || y < 0 || x + width > storage.width || y + height > storage.height) { error(s, INVALID_VALUE); return; }
    }
    function remember() {
      const info = { width, height, type };
      if (cube) (t.faces ||= new Map()).set(target, info);
      else assignRecord(t, info);
    }
    const allocate = () => cube ? command(96, [s.activeTexture, target, width]) : command(76, [s.activeTexture, width, height]);
    const size = width * height * 4;
    if (size > 67108864) { error(s, OUT_OF_MEMORY); return; }
    if (!imageOverload && pixels == null && !sub) {
      if (invoke(s, allocate())?.ok) remember();
      return;
    }
    let data = image?.data;
    if (!image) {
      const kind = typedArrayKind(pixels);
      if (packed ? kind !== 'Uint16Array' : kind !== 'Uint8Array' && kind !== 'Uint8ClampedArray') { error(s, INVALID_OPERATION); return; }
      data = bufferSourceBytes(pixels);
    }
    const row = width * 4, inputRow = packed && !image ? width * 2 : row;
    let stride = image ? row : Math.ceil(inputRow / s.unpackAlignment) * s.unpackAlignment;
    if (byteLength(data) < (height ? stride * (height - 1) + inputRow : 0)) { error(s, INVALID_OPERATION); return; }
    if (packed && !image) {
      const words = new PackedWords(byteBuffer(data), byteOffset(data), byteLength(data) / 2);
      const expanded = bytes(size);
      for (let y = 0, j = 0; y < height; ++y) {
        for (let x = 0; x < width; ++x) {
          const v = words[y * stride / 2 + x];
          if (type === 0x8033) {
            expanded[j++] = (v >>> 12) * 17;
            expanded[j++] = ((v >>> 8) & 15) * 17;
            expanded[j++] = ((v >>> 4) & 15) * 17;
            expanded[j++] = (v & 15) * 17;
          } else {
            for (let shift = 11; shift > 0; shift -= 5) {
              const c = (v >>> shift) & 31;
              expanded[j++] = (c << 3) | (c >>> 2);
            }
            expanded[j++] = (v & 1) * 255;
          }
        }
      }
      data = expanded;
      stride = row;
    }
    const flip = s.unpackFlip !== !!image?.bottomUp;
    const convertAlpha = s.unpackPremultiply !== !!image?.premultiplied;
    if (stride !== row || flip || convertAlpha) {
      const converted = bytes(size);
      for (let rowIndex = 0; rowIndex < height; rowIndex++) {
        const destination = (flip ? height - 1 - rowIndex : rowIndex) * row;
        setBytes(converted, new BufferBytes(byteBuffer(data), byteOffset(data) + rowIndex * stride, row), destination);
      }
      // Premultiplication of packed RGBA4 data must return to four bits
      // before expansion. Image sources are quantized separately below.
      const repack4444 = !image && type === 0x8033;
      if (convertAlpha) for (let offset = 0; offset < size; offset += 4) {
        const alpha = converted[offset + 3] / 255;
        const scale = s.unpackPremultiply || !alpha ? alpha : 1 / alpha;
        for (let channel = offset; channel < offset + 3; channel++) {
          const value = converted[channel] * scale;
          converted[channel] = repack4444 ? (value >>> 4) * 17 : Math.min(255, Math.round(value));
        }
      }
      data = converted;
    } else if (byteLength(data) !== size) data = new BufferBytes(byteBuffer(data), byteOffset(data), size);
    if (packed && image) {
      const quantized = bytes(size);
      for (let i = 0; i < size; ++i) {
        const bits = type === 0x8033 ? 4 : i % 4 === 3 ? 1 : 5;
        const c = data[i] >>> (8 - bits);
        quantized[i] = bits === 5 ? (c << 3) | (c >>> 2) : c * (bits === 4 ? 17 : 255);
      }
      data = quantized;
    }
    const patchCommand = (offset, rows) => cube
      ? command(98, [s.activeTexture, target, x, offset, width, rows])
      : command(60, [s.activeTexture, x, offset, width, rows, rows * row]);
    if (size <= 4194304) {
      const header = sub ? patchCommand(y, height) : cube
        ? command(97, [s.activeTexture, target, width]) : command(26, [s.activeTexture, width, height, size]);
      if (invoke(s, append([header, data]))?.ok && !sub) remember();
      return;
    }
    if (!sub) {
      if (!invoke(s, allocate())?.ok) return;
      remember();
    }
    const rowsPerUpload = (4194304 / row) | 0;
    const buffer = byteBuffer(data), offset = byteOffset(data);
    for (let firstRow = 0; firstRow < height; firstRow += rowsPerUpload) {
      const rows = height - firstRow < rowsPerUpload ? height - firstRow : rowsPerUpload;
      const patch = new BufferBytes(buffer, offset + firstRow * row, rows * row);
      if (!invoke(s, append([patchCommand(y + firstRow, rows), patch]))?.ok) return;
    }
  }

  function drawIndexed(s, mode, count, type, offset, instances, instanced = false, start = 0, end = 0) {
    mode >>>= 0; count |= 0; type >>>= 0;
    offset = signedOffset(offset);
    instances = instanced ? instances | 0 : null;
    if (!alive(s)) return;
    const step = type === 0x1401 ? 1 : type === 0x1403 ? 2 : type === 0x1405 && s.webgl2 ? 4 : 0;
    if (mode > 6 || !step) { error(s, INVALID_ENUM); return; }
    if (end < start || count < 0 || offset < 0 || instances < 0) { error(s, INVALID_VALUE); return; }
    if (offset > 0xffffffff || offset % step) { error(s, INVALID_OPERATION); return; }
    const b = boundBuffer(s, 0x8893);
    if (!b || !s.program || (s.webgl2 && feedbackAlias(s)) || count && offset + count * step > (b.size || 0)) {
      error(s, INVALID_OPERATION); return;
    }
    const draw = instances === null && step !== 4
      ? command(32, [b.id, mode, count, type, offset])
      : command(99, [b.id, mode, count, type, offset, instances ?? 1]);
    if (invoke(s, draw)?.ok) damage(s);
  }

  // An unsignaled fence must stay unsignaled for this whole turn. Schedule
  // one notification per context without retaining wrappers or native names.
  function deferSyncPoll(names, data) {
    if (!names.syncTask) {
      names.syncTask = {};
      _scheduleAfter(0, () => { names.syncTask = null; });
    }
    data.pendingTask = names.syncTask;
  }
  function context2(gl) {
    const s = context(gl);
    if (!s.webgl2) throw new TypeError('Expected a WebGL2RenderingContext');
    return s;
  }
  function selectVertexArray(s, object, data) {
    // ARRAY_BUFFER and current constant attribute values are context state.
    // Only element binding, pointers, enables and divisors follow the VAO.
    const previous = s.vertexArray ? objectData(s.vertexArray) : s.defaultArray;
    previous.elementBuffer = s.elementBuffer;
    previous.attributesState = s.attributesState;
    previous.enabledAttributes = s.enabledAttributes;
    previous.divisors = s.divisors;
    const next = data || s.defaultArray;
    s.vertexArray = object ?? null;
    s.elementBuffer = next.elementBuffer ?? null;
    s.attributesState = next.attributesState ?? new Map();
    s.enabledAttributes = next.enabledAttributes ?? new Set();
    s.divisors = next.divisors ?? new Map();
    if (data) data.bound = true;
  }
  function checkUniformProgram(program) {
    if (objectData(program)?.kind !== 'Program') throw new TypeError('Expected WebGLProgram');
  }
  function uniformSequence(s, source, names) {
    if (source === null || (typeof source !== 'object' && typeof source !== 'function'))
      throw new TypeError('Expected a uniform sequence');
    const list = [];
    for (const item of source) {
      if (list.length >= 4096) { error(s, OUT_OF_MEMORY); return null; }
      if (names) {
        const name = `${item}`;
        // Unrepresentable names cannot identify a supported active uniform.
        list.push(name.length <= 256 && !/[^\x01-\x7f]/.test(name) ? name : null);
      } else list.push(item >>> 0);
    }
    return list;
  }
  function uniformValues(s, program, list, pname) {
    const names = pname === undefined;
    if (!alive(s) || !list) return null;
    const p = resource(s, program, 'Program');
    if (!p) return null;
    if (!names && (pname < 0x8a37 || pname > 0x8a3e || pname === 0x8a39)) {
      error(s, INVALID_ENUM); return null;
    }
    // The helper accepts up to 64 commands per batch. Preserve order and
    // duplicates, and return no partial array if any command fails.
    const result = [];
    for (let start = 0; start < list.length; start += 64) {
      const commands = [];
      const end = Math.min(start + 64, list.length);
      for (let i = start; i < end; i++) {
        const item = list[i];
        if (item !== null) commands.push(names ? named(135, p.id, item) : command(137, [p.id, item, pname]));
      }
      const response = commands.length ? send(s, commands) : null;
      if (commands.length && !response?.ok) return null;
      let pos = 0;
      for (let i = start; i < end; i++) {
        if (list[i] === null) { result.push(0xffffffff); continue; }
        const reply = response.replies[pos++];
        if (!reply || byteLength(reply) !== 4) return null;
        const value = readUint32(new BufferView(byteBuffer(reply), byteOffset(reply), 4), 0, true);
        result.push(names ? value : pname === 0x8a3e ? !!value : value | 0);
      }
    }
    return s.owner.array(result);
  }
  function uniformBlockValue(s, program, index, pname, name) {
    if (!alive(s)) return null;
    const p = resource(s, program, 'Program');
    if (!p) return null;
    const boolean = pname === 0x8a44 || pname === 0x8a46;
    if (!name && !boolean && pname !== 0x8a3f && pname !== 0x8a40 && pname !== 0x8a42 && pname !== 0x8a43) {
      error(s, INVALID_ENUM); return null;
    }
    const response = invoke(s, command(138, [p.id, index, pname]));
    const reply = response?.replies[0];
    const vector = pname === 0x8a43;
    if (!response?.ok || !reply || byteLength(reply) !== (name || vector ? 4100 : 4)) return null;
    const view = new BufferView(byteBuffer(reply), byteOffset(reply), byteLength(reply));
    const value = readUint32(view, 0, true);
    if (name) return value <= 4096
      ? decoder.decode(new BufferBytes(byteBuffer(reply), byteOffset(reply) + 4, value)) : null;
    if (!vector) return boolean ? !!value : value | 0;
    if (value > 1024) return null;
    const result = s.owner.uintArray(value);
    for (let i = 0; i < value; i++) result[i] = readUint32(view, 4 + i * 4, true);
    return result;
  }
  function validBindingIndex(s, uniform, index) {
    const key = uniform ? 'uniformBindingLimit' : 'feedbackBindingLimit';
    const limit = s[key] ??= parameter(s, uniform ? 0x8a2f : 0x8c8b);
    if (index >= limit) { error(s, INVALID_VALUE); return false; }
    return !s.lost;
  }
  function feedbackState(s) {
    return s.feedback ? objectData(s.feedback) : (s.feedbackDefault ||= { __proto__: recordPrototype });
  }
  function setFeedbackCapture(s, op, args) {
    if (invoke(s, command(op, args))?.ok) feedbackState(s).capturing = op === 121 || op === 124;
  }
  function detachFeedbackBuffer(s, buffer) {
    const bindings = feedbackState(s).bindings;
    if (bindings) for (const [index, value] of bindings) {
      if (value === buffer) bindings.delete(index);
    }
  }
  class WebGL2RenderingContext {
    constructor(key, state) {
      if (key !== token) throw new TypeError('Illegal constructor');
      ops.op_native_webgl_metadata(this, state, 0);
      setContextRecord(this, state);
    }
    createTransformFeedback() {
      context2(this);
      return create(this, 'TransformFeedback', 117);
    }
    isTransformFeedback(object) {
      context2(this);
      if (!arguments.length) throw new TypeError('Missing transform feedback');
      if (object != null && objectData(object)?.kind !== 'TransformFeedback')
        throw new TypeError('Expected WebGLTransformFeedback');
      return isResource(this, object, 'TransformFeedback') && !!objectData(object).bound;
    }
    bindTransformFeedback(target, object) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing transform feedback arguments');
      target >>>= 0;
      if (!alive(s)) return;
      if (target !== 0x8e22) { error(s, INVALID_ENUM); return; }
      const data = resource(s, object, 'TransformFeedback', true);
      if (data !== undefined && invoke(s, command(118, [data?.id || 0]))?.ok) {
        s.feedback = object ?? null;
        if (data) data.bound = true;
      }
    }
    deleteTransformFeedback(object) {
      const s = context2(this);
      if (!arguments.length) throw new TypeError('Missing transform feedback');
      if (remove(this, object, 'TransformFeedback', 119) && s.feedback === object) s.feedback = null;
    }
    transformFeedbackVaryings(program, varyings, bufferMode) {
      const s = context2(this);
      if (arguments.length < 3 || !varyings || typeof varyings[Symbol.iterator] !== 'function')
        throw new TypeError('Expected a program, sequence of varying names and mode');
      const parts = [null];
      for (const value of varyings) {
        const name = `${value}`;
        if (!nameValid(s, name)) return;
        if (parts.length > 255) { error(s, INVALID_VALUE); return; }
        const text = encoder.encode(name);
        parts.push(words([byteLength(text)]), text);
      }
      bufferMode >>>= 0;
      if (!alive(s)) return;
      const data = resource(s, program, 'Program');
      if (!data) return;
      if (bufferMode !== 0x8c8c && bufferMode !== 0x8c8d) { error(s, INVALID_ENUM); return; }
      parts[0] = command(116, [data.id, bufferMode, (parts.length-1)/2]);
      invoke(s, append(parts));
    }
    getTransformFeedbackVarying(program, index) {
      context2(this);
      if (arguments.length < 2) throw new TypeError('Missing varying index');
      return activeInfo(this, program, index >>> 0, false, true);
    }
    getUniformIndices(program, names) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing uniform names');
      checkUniformProgram(program);
      return uniformValues(s, program, uniformSequence(s, names, true));
    }
    getActiveUniforms(program, indices, pname) {
      const s = context2(this);
      if (arguments.length < 3) throw new TypeError('Missing active uniform arguments');
      checkUniformProgram(program);
      const list = uniformSequence(s, indices, false);
      return uniformValues(s, program, list, pname >>> 0);
    }
    getUniformBlockIndex(program, name) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing uniform block name');
      checkUniformProgram(program);
      name = `${name}`;
      if (!alive(s)) return 0;
      const p = resource(s, program, 'Program');
      if (!p || !nameValid(s, name)) return 0;
      return intReply(s, named(136, p.id, name)) >>> 0;
    }
    getActiveUniformBlockParameter(program, index, pname) {
      const s = context2(this);
      if (arguments.length < 3) throw new TypeError('Missing uniform block arguments');
      checkUniformProgram(program);
      return uniformBlockValue(s, program, index >>> 0, pname >>> 0, false);
    }
    getActiveUniformBlockName(program, index) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing uniform block index');
      checkUniformProgram(program);
      return uniformBlockValue(s, program, index >>> 0, 0x8a41, true);
    }
    uniformBlockBinding(program, index, binding) {
      const s = context2(this);
      if (arguments.length < 3) throw new TypeError('Missing uniform block binding');
      checkUniformProgram(program);
      index >>>= 0; binding >>>= 0;
      if (!alive(s)) return;
      const p = resource(s, program, 'Program');
      if (p && validBindingIndex(s, true, binding)) invoke(s, command(139, [p.id, index, binding]));
    }
    bindBufferBase(target, index, buffer) {
      const s = context2(this);
      if (arguments.length < 3) throw new TypeError('Missing indexed buffer arguments');
      target >>>= 0; index >>>= 0;
      if (!alive(s)) return;
      const uniform = target === 0x8a11;
      if (!uniform && target !== 0x8c8e) { error(s, INVALID_ENUM); return; }
      if (!validBindingIndex(s, uniform, index)) return;
      const b = resource(s, buffer, 'Buffer', true);
      if (b === undefined) return;
      if (b?.target === 0x8893) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(uniform ? 140 : 120, [index, b?.id || 0]))?.ok) {
        const bindings = uniform ? s.uniformBindings : (feedbackState(s).bindings ||= new Map());
        if (uniform) s.uniformRanges.delete(index);
        if (b) {
          b.target = 0x8892; b.bound = true;
          bindings.set(index, buffer);
        } else bindings.delete(index);
        s[bufferSlot(s, target)] = buffer ?? null;
      }
    }
    bindBufferRange(target, index, buffer, offset, size) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing indexed buffer range arguments');
      target >>>= 0; index >>>= 0;
      if (buffer != null && objectData(buffer)?.kind !== 'Buffer') throw new TypeError('Expected WebGLBuffer');
      offset = signedOffset(offset); size = signedOffset(size);
      if (!alive(s)) return;
      if (target !== 0x8a11) { error(s, INVALID_ENUM); return; }
      if (!validBindingIndex(s, true, index)) return;
      const b = resource(s, buffer, 'Buffer', true);
      if (b === undefined) return;
      if (offset < 0 || size < 0 || (b && !size)) { error(s, INVALID_VALUE); return; }
      if (offset > 0x7fffffff || size > 0x7fffffff || b?.target === 0x8893) {
        error(s, INVALID_OPERATION); return;
      }
      // The store can be allocated after binding. GLES checks alignment
      // at bind time and validates the actual storage at draw time.
      const bind = b ? command(141, [index, b.id, offset, size]) : command(140, [index, 0]);
      if (!invoke(s, bind)?.ok) return;
      if (b) {
        b.target = 0x8892; b.bound = true;
        s.uniformBindings.set(index, buffer);
        s.uniformRanges.set(index, { offset, size });
      } else {
        s.uniformBindings.delete(index);
        s.uniformRanges.delete(index);
      }
      s.uniformBuffer = buffer ?? null;
    }
    getIndexedParameter(target, index) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing indexed parameter arguments');
      target >>>= 0; index >>>= 0;
      if (!alive(s)) return null;
      const uniform = target >= 0x8a28 && target <= 0x8a2a;
      if (!uniform && target !== 0x8c8f && target !== 0x8c84 && target !== 0x8c85) { error(s, INVALID_ENUM); return null; }
      if (!validBindingIndex(s, uniform, index)) return null;
      if (uniform) {
        if (target === 0x8a28) return s.uniformBindings.get(index) ?? null;
        const range = s.uniformRanges.get(index);
        return (target === 0x8a29 ? range?.offset : range?.size) ?? 0;
      }
      // A base binding covers the entire store without an explicit range.
      if (target !== 0x8c8f) return 0;
      return feedbackState(s).bindings?.get(index) ?? null;
    }
    beginTransformFeedback(mode) {
      const s = context2(this);
      if (!arguments.length) throw new TypeError('Missing transform feedback mode');
      mode >>>= 0;
      if (!alive(s)) return;
      if (mode !== 0 && mode !== 1 && mode !== 4) { error(s, INVALID_ENUM); return; }
      setFeedbackCapture(s, 121, [mode]);
    }
    endTransformFeedback() { setFeedbackCapture(context2(this), 122); }
    pauseTransformFeedback() { setFeedbackCapture(context2(this), 123); }
    resumeTransformFeedback() { setFeedbackCapture(context2(this), 124); }
    vertexAttribIPointer(index, size, type, stride, offset) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing integer attribute arguments');
      index >>>= 0; size |= 0; type >>>= 0; stride |= 0; offset = signedOffset(offset);
      if (!alive(s) || !indexValid(s, index)) return;
      if (type < 0x1400 || type > 0x1405) { error(s, INVALID_ENUM); return; }
      if (offset < 0 || size < 1 || size > 4 || stride < 0 || stride > 255) { error(s, INVALID_VALUE); return; }
      if (offset > 0x7fffffff) { error(s, INVALID_OPERATION); return; }
      const buffer = resource(s, s.arrayBuffer, 'Buffer', true);
      if (buffer === undefined) return;
      if (invoke(s, command(125, [index, buffer?.id || 0, size, type, stride, offset]))?.ok)
        s.attributesState.set(index, {buffer:s.arrayBuffer, size, type, normalized:false, stride, offset, integer:true});
    }
    drawBuffers(buffers) {
      const s = context2(this);
      if (!buffers || typeof buffers[Symbol.iterator] !== 'function') throw new TypeError('Expected a draw buffer sequence');
      const values = [];
      for (const buffer of buffers) {
        if (values.length === 16) { error(s, INVALID_VALUE); return; }
        values.push(buffer >>> 0);
      }
      if (!alive(s)) return;
      if (!s.framebuffer && (values.length !== 1 || (values[0] !== 0 && values[0] !== 0x405))) {
        error(s, INVALID_OPERATION); return;
      }
      invoke(s, command(126, [values.length, ...values]));
    }
    createVertexArray() {
      context2(this);
      return create(this, 'VertexArrayObject', 104);
    }
    bindVertexArray(array) {
      const s = context2(this);
      if (!arguments.length) throw new TypeError('Missing vertex array');
      if (!alive(s)) return;
      const data = resource(s, array, 'VertexArrayObject', true);
      if (data === undefined || s.vertexArray === array) return;
      if (invoke(s, command(105, [data?.id || 0]))?.ok) selectVertexArray(s, array, data);
    }
    deleteVertexArray(array) {
      const s = context2(this);
      if (!arguments.length) throw new TypeError('Missing vertex array');
      if (remove(this, array, 'VertexArrayObject', 106) && s.vertexArray === array)
        selectVertexArray(s, null, null);
    }
    isVertexArray(array) {
      context2(this);
      if (!arguments.length) throw new TypeError('Missing vertex array');
      if (array != null && objectData(array)?.kind !== 'VertexArrayObject')
        throw new TypeError('Expected WebGLVertexArrayObject');
      return isResource(this, array, 'VertexArrayObject') && !!objectData(array).bound;
    }
    getBufferSubData(target, offset, destination) {
      transferBufferRange(this, arguments, true);
    }
    fenceSync(condition, flags) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing fence arguments');
      condition >>>= 0; flags >>>= 0;
      if (!alive(s)) return create(this, 'Sync', 109);
      if (condition !== 0x9117) { error(s, INVALID_ENUM); return null; }
      if (flags) { error(s, INVALID_VALUE); return null; }
      const sync = create(this, 'Sync', 109);
      if (sync) deferSyncPoll(s.next, objectData(sync));
      return sync;
    }
    deleteSync(sync) {
      context2(this);
      if (!arguments.length) throw new TypeError('Missing sync');
      remove(this, sync, 'Sync', 110);
    }
    isSync(sync) {
      context2(this);
      if (!arguments.length) throw new TypeError('Missing sync');
      if (sync != null && objectData(sync)?.kind !== 'Sync') throw new TypeError('Expected WebGLSync');
      return isResource(this, sync, 'Sync');
    }
    clientWaitSync(sync, flags, timeout) {
      const s = context2(this);
      if (arguments.length < 3 || objectData(sync)?.kind !== 'Sync') throw new TypeError('Expected WebGLSync, flags and timeout');
      flags >>>= 0; timeout = signedOffset(timeout);
      if (!alive(s)) return 0x911d;
      const data = resource(s, sync, 'Sync');
      if (!data) return 0x911d;
      if (flags > 1 || timeout !== 0) { error(s, INVALID_OPERATION); return 0x911d; }
      if (data.signaled) return 0x911a;
      if (data.pendingTask === s.next.syncTask) {
        if (flags && !invoke(s, command(100))?.ok) return 0x911d;
        return 0x911b;
      }
      const result = intReply(s, command(111, [data.id, flags]), 0x911d);
      if (result === 0x911b) deferSyncPoll(s.next, data);
      else if (result === 0x911a || result === 0x911c) data.signaled = true;
      return result || 0x911d;
    }
    waitSync(sync, flags, timeout) {
      const s = context2(this);
      if (arguments.length < 3 || objectData(sync)?.kind !== 'Sync') throw new TypeError('Expected WebGLSync, flags and timeout');
      flags >>>= 0; timeout = signedOffset(timeout);
      if (!alive(s)) return;
      const data = resource(s, sync, 'Sync');
      if (!data) return;
      if (flags || timeout !== -1) { error(s, INVALID_VALUE); return; }
      invoke(s, command(112, [data.id]));
    }
    getSyncParameter(sync, pname) {
      const s = context2(this);
      if (arguments.length < 2 || objectData(sync)?.kind !== 'Sync') throw new TypeError('Expected WebGLSync and parameter name');
      pname >>>= 0;
      if (!alive(s)) return null;
      const data = resource(s, sync, 'Sync');
      if (!data) return null;
      if (pname < 0x9112 || pname > 0x9115) { error(s, INVALID_ENUM); return null; }
      if (pname === 0x9114) {
        if (data.signaled) return 0x9119;
        if (data.pendingTask === s.next.syncTask) return 0x9118;
      }
      const value = intReply(s, command(113, [data.id, pname]), null);
      if (pname === 0x9114 && value === 0x9118) deferSyncPoll(s.next, data);
      else if (pname === 0x9114 && value === 0x9119) data.signaled = true;
      return value;
    }
    uniform1ui(location, x) { setUniform(this, arguments, 1, 'ui'); }
    uniform2ui(location, x, y) { setUniform(this, arguments, 2, 'ui'); }
    uniform3ui(location, x, y, z) { setUniform(this, arguments, 3, 'ui'); }
    uniform4ui(location, x, y, z, w) { setUniform(this, arguments, 4, 'ui'); }
    uniform1uiv(location, values) { setUniform(this, arguments, 1, 'uiv'); }
    uniform2uiv(location, values) { setUniform(this, arguments, 2, 'uiv'); }
    uniform3uiv(location, values) { setUniform(this, arguments, 3, 'uiv'); }
    uniform4uiv(location, values) { setUniform(this, arguments, 4, 'uiv'); }
    uniformMatrix2x3fv(location, transpose, values) { setUniform(this, arguments, 2, 'matrix', 3); }
    uniformMatrix2x4fv(location, transpose, values) { setUniform(this, arguments, 2, 'matrix', 4); }
    uniformMatrix3x2fv(location, transpose, values) { setUniform(this, arguments, 3, 'matrix', 2); }
    uniformMatrix3x4fv(location, transpose, values) { setUniform(this, arguments, 3, 'matrix', 4); }
    uniformMatrix4x2fv(location, transpose, values) { setUniform(this, arguments, 4, 'matrix', 2); }
    uniformMatrix4x3fv(location, transpose, values) { setUniform(this, arguments, 4, 'matrix', 3); }
    copyBufferSubData(readTarget, writeTarget, readOffset, writeOffset, size) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing buffer copy arguments');
      readTarget >>>= 0; writeTarget >>>= 0;
      readOffset = signedOffset(readOffset); writeOffset = signedOffset(writeOffset); size = signedOffset(size);
      if (!alive(s)) return;
      if (!bufferSlot(s, readTarget) || !bufferSlot(s, writeTarget)) { error(s, INVALID_ENUM); return; }
      const src = boundBuffer(s, readTarget); if (!src) return;
      const dst = boundBuffer(s, writeTarget); if (!dst) return;
      if (src.target !== dst.target) { error(s, INVALID_OPERATION); return; }
      if (readOffset < 0 || writeOffset < 0 || size < 0 ||
          size > (src.size || 0) - readOffset || size > (dst.size || 0) - writeOffset ||
          (src === dst && Math.abs(writeOffset - readOffset) < size)) {
        error(s, INVALID_VALUE); return;
      }
      if (size) invoke(s, command(114, [src.id, readTarget, dst.id, writeTarget, readOffset, writeOffset, size]));
    }
    vertexAttribDivisor(index, divisor) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing attribute divisor arguments');
      index >>>= 0; divisor >>>= 0;
      if (!alive(s) || !indexValid(s, index)) return;
      if (invoke(s, command(92, [index, divisor]))?.ok) s.divisors.set(index, divisor);
    }
    drawRangeElements(mode, start, end, count, type, offset) {
      const s = context2(this);
      if (arguments.length < 6) throw new TypeError('Missing indexed range draw arguments');
      mode >>>= 0; start >>>= 0; end >>>= 0;
      drawIndexed(s, mode, count, type, offset, null, false, start, end);
    }
    drawElementsInstanced(mode, count, type, offset, instances) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing indexed instanced draw arguments');
      drawIndexed(s, mode, count, type, offset, instances, true);
    }
    drawArraysInstanced(mode, first, count, instances) {
      const s = context2(this);
      if (arguments.length < 4) throw new TypeError('Missing instanced draw arguments');
      mode >>>= 0; first |= 0; count |= 0; instances |= 0;
      if (!alive(s)) return;
      if (mode > 6) { error(s, INVALID_ENUM); return; }
      if (first < 0 || count < 0 || instances < 0) { error(s, INVALID_VALUE); return; }
      if (!s.program || (s.webgl2 && feedbackAlias(s))) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(93, [mode, first, count, instances]))?.ok) damage(s);
    }
    texStorage2D(target, levels, internalformat, width, height) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing texStorage2D arguments');
      target >>>= 0; levels |= 0; internalformat >>>= 0; width |= 0; height |= 0;
      if (!alive(s)) return;
      if (target !== 0x0de1 && target !== 0x8513) { error(s, INVALID_ENUM); return; }
      if (levels < 1 || width < 1 || height < 1 || width > 4096 || height > 4096) { error(s, INVALID_VALUE); return; }
      const maxLevels = 32 - Math.clz32(Math.max(width, height));
      if (levels > maxLevels || (target === 0x8513 && width !== height)) { error(s, INVALID_VALUE); return; }
      const map = target === 0x8513 ? s.cubes : s.textures;
      const t = resource(s, map.get(s.activeTexture), 'Texture'); if (!t) return;
      if (t.immutable) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(143, [s.activeTexture, target, levels, internalformat, width, height]))?.ok) {
        assignRecord(t, { width, height, immutable: true, internalFormat: internalformat, levels });
      }
    }
    blitFramebuffer(srcX0, srcY0, srcX1, srcY1, dstX0, dstY0, dstX1, dstY1, mask, filter) {
      const s = context2(this);
      if (arguments.length < 10) throw new TypeError('Missing blitFramebuffer arguments');
      srcX0 |= 0; srcY0 |= 0; srcX1 |= 0; srcY1 |= 0;
      dstX0 |= 0; dstY0 |= 0; dstX1 |= 0; dstY1 |= 0;
      mask >>>= 0; filter >>>= 0;
      if (!alive(s)) return;
      if (mask & ~(0x4000 | 0x0100 | 0x0400)) { error(s, INVALID_VALUE); return; }
      if (filter !== 0x2600 && filter !== 0x2601) { error(s, INVALID_ENUM); return; }
      if (invoke(s, command(145, [srcX0, srcY0, srcX1, srcY1, dstX0, dstY0, dstX1, dstY1, mask, filter]))?.ok) {
        damage(s);
      }
    }
    readBuffer(src) {
      const s = context2(this);
      if (arguments.length < 1) throw new TypeError('Missing readBuffer mode');
      src >>>= 0;
      if (!alive(s)) return;
      if (src !== 0 && src !== 0x0405 && (src < 0x8ce0 || src > 0x8cef)) { error(s, INVALID_ENUM); return; }
      invoke(s, command(159, [src]));
    }
    texImage3D(target, level, internalformat, width, height, depth, border, format, type, srcData, srcOffset = 0) {
      const s = context2(this);
      if (arguments.length < 10) throw new TypeError('Missing texImage3D arguments');
      target >>>= 0; level |= 0; internalformat >>>= 0;
      width |= 0; height |= 0; depth |= 0; border |= 0;
      format >>>= 0; type >>>= 0; srcOffset = srcOffset ? (srcOffset >>> 0) : 0;
      if (!alive(s)) return;
      if (target !== 0x806f && target !== 0x8c1a) { error(s, INVALID_ENUM); return; }
      if (level < 0 || level > 12 || border !== 0 || width < 0 || height < 0 || depth < 0 || width > 4096 || height > 4096 || depth > 2048) {
        error(s, INVALID_VALUE); return;
      }
      const bpt = webgl2BytesPerTexel(format, type);
      if (!bpt) { error(s, INVALID_ENUM); return; }
      const map = target === 0x806f ? s.textures3d : s.textures2dArray;
      const t = resource(s, map.get(s.activeTexture), 'Texture'); if (!t) return;
      const data = packTightTextureBytes(s, srcData, srcOffset, width, height, depth, bpt);
      if (data === undefined) return;
      const sliceBytes = width * height * bpt;
      const totalBytes = sliceBytes * depth;
      if (data === null) {
        if (invoke(s, command(148, [s.activeTexture, target, level, internalformat, width, height, depth, format, type, 0]))?.ok && level === 0) {
          assignRecord(t, { width, height, depth, type });
        }
        return;
      }
      if (totalBytes <= 4194304) {
        if (invoke(s, append([command(148, [s.activeTexture, target, level, internalformat, width, height, depth, format, type, 1, totalBytes]), data]))?.ok && level === 0) {
          assignRecord(t, { width, height, depth, type });
        }
        return;
      }
      if (!invoke(s, command(148, [s.activeTexture, target, level, internalformat, width, height, depth, format, type, 0]))?.ok) return;
      if (level === 0) assignRecord(t, { width, height, depth, type });
      const buf = byteBuffer(data), off = byteOffset(data);
      const slicesPerUpload = Math.max(1, (4194304 / Math.max(1, sliceBytes)) | 0);
      for (let z = 0; z < depth; z += slicesPerUpload) {
        const dz = Math.min(slicesPerUpload, depth - z);
        const chunkBytes = dz * sliceBytes;
        const chunk = new BufferBytes(buf, off + z * sliceBytes, chunkBytes);
        if (!invoke(s, append([command(149, [s.activeTexture, target, level, 0, 0, z, width, height, dz, format, type, chunkBytes]), chunk]))?.ok) return;
      }
    }
    texSubImage3D(target, level, xoffset, yoffset, zoffset, width, height, depth, format, type, srcData, srcOffset = 0) {
      const s = context2(this);
      if (arguments.length < 11) throw new TypeError('Missing texSubImage3D arguments');
      target >>>= 0; level |= 0;
      xoffset |= 0; yoffset |= 0; zoffset |= 0;
      width |= 0; height |= 0; depth |= 0;
      format >>>= 0; type >>>= 0; srcOffset = srcOffset ? (srcOffset >>> 0) : 0;
      if (!alive(s)) return;
      if (target !== 0x806f && target !== 0x8c1a) { error(s, INVALID_ENUM); return; }
      if (level < 0 || level > 12 || xoffset < 0 || yoffset < 0 || zoffset < 0 || width < 0 || height < 0 || depth < 0) {
        error(s, INVALID_VALUE); return;
      }
      const bpt = webgl2BytesPerTexel(format, type);
      if (!bpt) { error(s, INVALID_ENUM); return; }
      const map = target === 0x806f ? s.textures3d : s.textures2dArray;
      const t = resource(s, map.get(s.activeTexture), 'Texture'); if (!t) return;
      const data = packTightTextureBytes(s, srcData, srcOffset, width, height, depth, bpt);
      if (data === undefined || data === null) { if (data === null) error(s, INVALID_VALUE); return; }
      const sliceBytes = width * height * bpt;
      const totalBytes = sliceBytes * depth;
      if (totalBytes <= 4194304) {
        invoke(s, append([command(149, [s.activeTexture, target, level, xoffset, yoffset, zoffset, width, height, depth, format, type, totalBytes]), data]));
        return;
      }
      const buf = byteBuffer(data), off = byteOffset(data);
      const slicesPerUpload = Math.max(1, (4194304 / Math.max(1, sliceBytes)) | 0);
      for (let z = 0; z < depth; z += slicesPerUpload) {
        const dz = Math.min(slicesPerUpload, depth - z);
        const chunkBytes = dz * sliceBytes;
        const chunk = new BufferBytes(buf, off + z * sliceBytes, chunkBytes);
        if (!invoke(s, append([command(149, [s.activeTexture, target, level, xoffset, yoffset, zoffset + z, width, height, dz, format, type, chunkBytes]), chunk]))?.ok) return;
      }
    }
    vertexAttribI4i(index, x, y, z, w) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing integer vertex attribute arguments');
      index >>>= 0;
      if (!alive(s) || !indexValid(s, index)) return;
      invoke(s, command(150, [index, x | 0, y | 0, z | 0, w | 0]));
    }
    vertexAttribI4ui(index, x, y, z, w) {
      const s = context2(this);
      if (arguments.length < 5) throw new TypeError('Missing unsigned integer vertex attribute arguments');
      index >>>= 0;
      if (!alive(s) || !indexValid(s, index)) return;
      invoke(s, command(151, [index, x >>> 0, y >>> 0, z >>> 0, w >>> 0]));
    }
    vertexAttribI4iv(index, values) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing integer vertex attribute arguments');
      index >>>= 0;
      if (values === null || (typeof values !== 'object' && typeof values !== 'function')) throw new TypeError('Expected an integer sequence');
      const out = [];
      for (const v of values) { if (out.length < 4) out.push(v | 0); }
      if (!alive(s) || !indexValid(s, index)) return;
      if (out.length < 4) { error(s, INVALID_VALUE); return; }
      invoke(s, command(150, [index, out[0], out[1], out[2], out[3]]));
    }
    vertexAttribI4uiv(index, values) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing unsigned integer vertex attribute arguments');
      index >>>= 0;
      if (values === null || (typeof values !== 'object' && typeof values !== 'function')) throw new TypeError('Expected an unsigned integer sequence');
      const out = [];
      for (const v of values) { if (out.length < 4) out.push(v >>> 0); }
      if (!alive(s) || !indexValid(s, index)) return;
      if (out.length < 4) { error(s, INVALID_VALUE); return; }
      invoke(s, command(151, [index, out[0], out[1], out[2], out[3]]));
    }
    createQuery() {
      context2(this);
      return create(this, 'Query', 152);
    }
    deleteQuery(query) {
      const s = context2(this);
      if (!arguments.length) throw new TypeError('Missing query');
      if (remove(this, query, 'Query', 153)) {
        for (const [target, active] of s.activeQueries) {
          if (active === query) s.activeQueries.delete(target);
        }
      }
    }
    isQuery(query) {
      context2(this);
      if (!arguments.length) throw new TypeError('Missing query');
      if (query != null && objectData(query)?.kind !== 'Query') throw new TypeError('Expected WebGLQuery');
      return isResource(this, query, 'Query');
    }
    beginQuery(target, query) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing beginQuery arguments');
      if (objectData(query)?.kind !== 'Query') throw new TypeError('Expected WebGLQuery');
      target >>>= 0;
      if (!alive(s)) return;
      if (target !== 0x8c2f && target !== 0x8d6a && target !== 0x8c88) { error(s, INVALID_ENUM); return; }
      const q = resource(s, query, 'Query'); if (!q) return;
      if (s.activeQueries.has(target) || (q.target && q.target !== target)) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(154, [target, q.id]))?.ok) {
        q.target = target;
        s.activeQueries.set(target, query);
      }
    }
    endQuery(target) {
      const s = context2(this);
      if (!arguments.length) throw new TypeError('Missing endQuery target');
      target >>>= 0;
      if (!alive(s)) return;
      if (target !== 0x8c2f && target !== 0x8d6a && target !== 0x8c88) { error(s, INVALID_ENUM); return; }
      if (!s.activeQueries.has(target)) { error(s, INVALID_OPERATION); return; }
      if (invoke(s, command(155, [target]))?.ok) {
        s.activeQueries.delete(target);
      }
    }
    getQuery(target, pname) {
      const s = context2(this);
      if (arguments.length < 2) throw new TypeError('Missing getQuery arguments');
      target >>>= 0; pname >>>= 0;
      if (!alive(s)) return null;
      if (target !== 0x8c2f && target !== 0x8d6a && target !== 0x8c88) { error(s, INVALID_ENUM); return null; }
      if (pname !== 0x8865) { error(s, INVALID_ENUM); return null; }
      return s.activeQueries.get(target) ?? null;
    }
    getQueryParameter(query, pname) {
      const s = context2(this);
      if (arguments.length < 2 || objectData(query)?.kind !== 'Query') throw new TypeError('Expected WebGLQuery and parameter name');
      pname >>>= 0;
      if (!alive(s)) return null;
      const q = resource(s, query, 'Query'); if (!q) return null;
      if (pname !== 0x8866 && pname !== 0x8867) { error(s, INVALID_ENUM); return null; }
      for (const active of s.activeQueries.values()) {
        if (active === query) { error(s, INVALID_OPERATION); return null; }
      }
      const value = intReply(s, command(156, [q.id, pname]), null);
      if (value === null) return null;
      return pname === 0x8867 ? !!value : (value >>> 0);
    }
  }
  // The two WebGL interfaces share operations without inheriting from each other.
  for (const name of Object.getOwnPropertyNames(WebGLRenderingContext.prototype)) {
    if (name === 'constructor' || Object.hasOwn(WebGL2RenderingContext.prototype, name)) continue;
    Object.defineProperty(WebGL2RenderingContext.prototype, name,
      Object.getOwnPropertyDescriptor(WebGLRenderingContext.prototype, name));
  }
  __obscuraWebGL2Context = gl => getContextRecord(gl)?.webgl2;
  const extraConstants = {
    UNIFORM_BUFFER: 0x8a11, UNIFORM_BUFFER_BINDING: 0x8a28, UNIFORM_BUFFER_START: 0x8a29,
    UNIFORM_BUFFER_SIZE: 0x8a2a, MAX_VERTEX_UNIFORM_BLOCKS: 0x8a2b, MAX_FRAGMENT_UNIFORM_BLOCKS: 0x8a2d,
    MAX_COMBINED_UNIFORM_BLOCKS: 0x8a2e, MAX_UNIFORM_BUFFER_BINDINGS: 0x8a2f, MAX_UNIFORM_BLOCK_SIZE: 0x8a30,
    MAX_COMBINED_VERTEX_UNIFORM_COMPONENTS: 0x8a31, MAX_COMBINED_FRAGMENT_UNIFORM_COMPONENTS: 0x8a33,
    UNIFORM_BUFFER_OFFSET_ALIGNMENT: 0x8a34, ACTIVE_UNIFORM_BLOCKS: 0x8a36,
    UNIFORM_TYPE: 0x8a37, UNIFORM_SIZE: 0x8a38, UNIFORM_BLOCK_INDEX: 0x8a3a,
    UNIFORM_OFFSET: 0x8a3b, UNIFORM_ARRAY_STRIDE: 0x8a3c, UNIFORM_MATRIX_STRIDE: 0x8a3d,
    UNIFORM_IS_ROW_MAJOR: 0x8a3e, UNIFORM_BLOCK_BINDING: 0x8a3f, UNIFORM_BLOCK_DATA_SIZE: 0x8a40,
    UNIFORM_BLOCK_ACTIVE_UNIFORMS: 0x8a42, UNIFORM_BLOCK_ACTIVE_UNIFORM_INDICES: 0x8a43,
    UNIFORM_BLOCK_REFERENCED_BY_VERTEX_SHADER: 0x8a44, UNIFORM_BLOCK_REFERENCED_BY_FRAGMENT_SHADER: 0x8a46,
    INVALID_INDEX: 0xffffffff,
    FRAGMENT_SHADER_DERIVATIVE_HINT: 0x8b8b,
    TRANSFORM_FEEDBACK: 0x8e22, TRANSFORM_FEEDBACK_BINDING: 0x8e25,
    TRANSFORM_FEEDBACK_ACTIVE: 0x8e24, TRANSFORM_FEEDBACK_PAUSED: 0x8e23,
    TRANSFORM_FEEDBACK_BUFFER: 0x8c8e, TRANSFORM_FEEDBACK_BUFFER_BINDING: 0x8c8f,
    TRANSFORM_FEEDBACK_BUFFER_START: 0x8c84, TRANSFORM_FEEDBACK_BUFFER_SIZE: 0x8c85,
    TRANSFORM_FEEDBACK_BUFFER_MODE: 0x8c7f, TRANSFORM_FEEDBACK_VARYINGS: 0x8c83,
    MAX_TRANSFORM_FEEDBACK_SEPARATE_COMPONENTS: 0x8c80,
    MAX_TRANSFORM_FEEDBACK_INTERLEAVED_COMPONENTS: 0x8c8a,
    MAX_TRANSFORM_FEEDBACK_SEPARATE_ATTRIBS: 0x8c8b,
    INTERLEAVED_ATTRIBS: 0x8c8c, SEPARATE_ATTRIBS: 0x8c8d,
    VERTEX_ATTRIB_ARRAY_INTEGER: 0x88fd, RASTERIZER_DISCARD: 0x8c89,
    STREAM_READ: 0x88e1, STREAM_COPY: 0x88e2, STATIC_READ: 0x88e5, STATIC_COPY: 0x88e6,
    DYNAMIC_READ: 0x88e9, DYNAMIC_COPY: 0x88ea,
    MAX_CLIENT_WAIT_TIMEOUT_WEBGL: 0x9247, TIMEOUT_IGNORED: -1, SYNC_FLUSH_COMMANDS_BIT: 1,
    OBJECT_TYPE: 0x9112, SYNC_CONDITION: 0x9113, SYNC_STATUS: 0x9114, SYNC_FLAGS: 0x9115,
    SYNC_FENCE: 0x9116, SYNC_GPU_COMMANDS_COMPLETE: 0x9117, UNSIGNALED: 0x9118, SIGNALED: 0x9119,
    ALREADY_SIGNALED: 0x911a, TIMEOUT_EXPIRED: 0x911b, CONDITION_SATISFIED: 0x911c, WAIT_FAILED: 0x911d,
    UNSIGNED_INT_VEC2: 0x8dc6, UNSIGNED_INT_VEC3: 0x8dc7, UNSIGNED_INT_VEC4: 0x8dc8,
    FLOAT_MAT2x3: 0x8b65, FLOAT_MAT2x4: 0x8b66, FLOAT_MAT3x2: 0x8b67,
    FLOAT_MAT3x4: 0x8b68, FLOAT_MAT4x2: 0x8b69, FLOAT_MAT4x3: 0x8b6a,
    VERTEX_ARRAY_BINDING: 0x85b5, VERTEX_ATTRIB_ARRAY_DIVISOR: 0x88fe, MAX_DRAW_BUFFERS: 0x8824,
    MAX_COLOR_ATTACHMENTS: 0x8cdf, MAX_SAMPLES: 0x8d57,
    COPY_READ_BUFFER: 0x8f36, COPY_WRITE_BUFFER: 0x8f37,
    COPY_READ_BUFFER_BINDING: 0x8f36, COPY_WRITE_BUFFER_BINDING: 0x8f37,
    MAX_FRAGMENT_UNIFORM_COMPONENTS: 0x8b49, MAX_VERTEX_UNIFORM_COMPONENTS: 0x8b4a,
    MAX_VARYING_COMPONENTS: 0x8b4b,
    ANY_SAMPLES_PASSED: 0x8c2f, ANY_SAMPLES_PASSED_CONSERVATIVE: 0x8d6a,
    TRANSFORM_FEEDBACK_PRIMITIVES_WRITTEN: 0x8c88,
    CURRENT_QUERY: 0x8865, QUERY_RESULT: 0x8866, QUERY_RESULT_AVAILABLE: 0x8867,
    READ_FRAMEBUFFER: 0x8ca8, DRAW_FRAMEBUFFER: 0x8ca9,
    READ_FRAMEBUFFER_BINDING: 0x8caa, DRAW_FRAMEBUFFER_BINDING: 0x8ca6,
    READ_BUFFER: 0x0c02, COLOR: 0x1800, DEPTH: 0x1801, STENCIL: 0x1802,
    MIN: 0x8007, MAX: 0x8008,
    TEXTURE_3D: 0x806f, TEXTURE_2D_ARRAY: 0x8c1a,
    TEXTURE_BINDING_3D: 0x806a, TEXTURE_BINDING_2D_ARRAY: 0x8c1d,
    TEXTURE_WRAP_R: 0x8072, TEXTURE_BASE_LEVEL: 0x813c, TEXTURE_MAX_LEVEL: 0x813d,
    TEXTURE_MIN_LOD: 0x813a, TEXTURE_MAX_LOD: 0x813b,
    TEXTURE_COMPARE_MODE: 0x884c, TEXTURE_COMPARE_FUNC: 0x884d, COMPARE_REF_TO_TEXTURE: 0x884e,
    TEXTURE_IMMUTABLE_FORMAT: 0x912f, TEXTURE_IMMUTABLE_LEVELS: 0x82df,
    MAX_3D_TEXTURE_SIZE: 0x8073, MAX_ARRAY_TEXTURE_LAYERS: 0x88ff,
    SAMPLER_3D: 0x8b5f, SAMPLER_2D_ARRAY: 0x8dc1,
    SAMPLER_2D_SHADOW: 0x8b62, SAMPLER_2D_ARRAY_SHADOW: 0x8dc4, SAMPLER_CUBE_SHADOW: 0x8dc5,
    RED: 0x1903, RG: 0x8227, RED_INTEGER: 0x8d94, RG_INTEGER: 0x8228,
    RGB_INTEGER: 0x8d98, RGBA_INTEGER: 0x8d99,
    R8: 0x8229, R8_SNORM: 0x8f94, RG8: 0x822b, RG8_SNORM: 0x8f95,
    RGB8: 0x8051, RGB8_SNORM: 0x8f96, RGBA8: 0x8058, RGBA8_SNORM: 0x8f97,
    SRGB: 0x8c40, SRGB8: 0x8c41, SRGB8_ALPHA8: 0x8c43,
    R16F: 0x822d, RG16F: 0x822f, RGB16F: 0x881b, RGBA16F: 0x881a,
    R32F: 0x822e, RG32F: 0x8230, RGB32F: 0x8815, RGBA32F: 0x8814,
    R11F_G11F_B10F: 0x8c3a, RGB9_E5: 0x8c3d,
    R8I: 0x8231, R8UI: 0x8232, R16I: 0x8233, R16UI: 0x8234, R32I: 0x8235, R32UI: 0x8236,
    RG8I: 0x8237, RG8UI: 0x8238, RG16I: 0x8239, RG16UI: 0x823a, RG32I: 0x823b, RG32UI: 0x823c,
    RGB8I: 0x8d8f, RGB8UI: 0x8d7d, RGB16I: 0x8d89, RGB16UI: 0x8d77, RGB32I: 0x8d83, RGB32UI: 0x8d71,
    RGBA8I: 0x8d8e, RGBA8UI: 0x8d7c, RGBA16I: 0x8d88, RGBA16UI: 0x8d76, RGBA32I: 0x8d82, RGBA32UI: 0x8d70,
    RGB10_A2: 0x8059, RGB10_A2UI: 0x906f,
    DEPTH_COMPONENT24: 0x81a6, DEPTH_COMPONENT32F: 0x8cac,
    DEPTH24_STENCIL8: 0x88f0, DEPTH32F_STENCIL8: 0x8cad,
    HALF_FLOAT: 0x140b, UNSIGNED_INT_24_8: 0x84fa,
    UNSIGNED_INT_2_10_10_10_REV: 0x8368, UNSIGNED_INT_10F_11F_11F_REV: 0x8c3b,
    UNSIGNED_INT_5_9_9_9_REV: 0x8c3e, FLOAT_32_UNSIGNED_INT_24_8_REV: 0x8dad,
    PIXEL_PACK_BUFFER: 0x88eb, PIXEL_UNPACK_BUFFER: 0x88ec,
    UNPACK_ROW_LENGTH: 0x0cf2, UNPACK_SKIP_ROWS: 0x0cf3, UNPACK_SKIP_PIXELS: 0x0cf4,
    UNPACK_SKIP_IMAGES: 0x806d, UNPACK_IMAGE_HEIGHT: 0x806e,
    PACK_ROW_LENGTH: 0x0d02, PACK_SKIP_ROWS: 0x0d03, PACK_SKIP_PIXELS: 0x0d04,
  };
  for (let i = 0; i < 16; i++) {
    extraConstants['DRAW_BUFFER' + i] = 0x8825 + i;
    extraConstants['COLOR_ATTACHMENT' + i] = 0x8ce0 + i;
  }
  for (const [name, value] of Object.entries({...constants, ...extraConstants})) {
    Object.defineProperty(WebGL2RenderingContext, name, { value, enumerable: true });
    Object.defineProperty(WebGL2RenderingContext.prototype, name, { value, enumerable: true });
  }
  Object.defineProperty(WebGL2RenderingContext.prototype, Symbol.toStringTag, { value: 'WebGL2RenderingContext', configurable: true });
  globalThis.WebGL2RenderingContext = WebGL2RenderingContext;
  for (const [name, value] of Object.entries(constants)) {
    Object.defineProperty(WebGLRenderingContext, name, { value, enumerable: true });
    Object.defineProperty(WebGLRenderingContext.prototype, name, { value, enumerable: true });
  }
  Object.defineProperty(WebGLRenderingContext.prototype, Symbol.toStringTag, { value: 'WebGLRenderingContext', configurable: true });
  Object.defineProperty(WebGLActiveInfo.prototype, Symbol.toStringTag, { value: 'WebGLActiveInfo', configurable: true });
  Object.defineProperty(WebGLShaderPrecisionFormat.prototype, Symbol.toStringTag, { value: 'WebGLShaderPrecisionFormat', configurable: true });
  globalThis.WebGLContextEvent = WebGLContextEvent;
  globalThis.WebGLRenderingContext = WebGLRenderingContext;
  globalThis.WebGLActiveInfo = WebGLActiveInfo;
  globalThis.WebGLShaderPrecisionFormat = WebGLShaderPrecisionFormat;
  // Host callbacks are installed after snapshot restore, when native ops are bound.
  __obscuraInitializeWebGL = () => {
    // Native bindings use V8's intrinsic; unmigrated JavaScript retains its actual source.
    /* NATIVE_FUNCTION_INTRINSIC */
    const bind = ops.op_native_webgl_bind_function;
    const install = (prototype, names, arities = {}) => {
      for (const name of names) {
        const descriptor = Object.getOwnPropertyDescriptor(prototype, name);
        if (!descriptor) continue;
        if (typeof descriptor.value === 'function') {
          descriptor.value = bind(descriptor.value, name, arities[name] ?? descriptor.value.length);
        } else if (descriptor.get || descriptor.set) {
          if (descriptor.get) descriptor.get = bind(descriptor.get, 'get ' + name, 0);
          if (descriptor.set) descriptor.set = bind(descriptor.set, 'set ' + name, 1);
        } else continue;
        descriptor.enumerable = true;
        Object.defineProperty(prototype, name, descriptor);
      }
    };
    install(loseContextPrototype, ['loseContext', 'restoreContext']);
    install(WebGLRenderingContext.prototype,
      Object.getOwnPropertyNames(WebGLRenderingContext.prototype).filter(name => name !== 'constructor' && !name.startsWith('_')),
      { texImage2D: 6, texSubImage2D: 7 });
    install(WebGL2RenderingContext.prototype,
      Object.getOwnPropertyNames(WebGL2RenderingContext.prototype).filter(name => name !== 'constructor' && !name.startsWith('_')),
      { texImage2D: 6, texSubImage2D: 7 });
    install(HTMLCanvasElement.prototype, ['getContext', 'toDataURL', 'toBlob', 'width', 'height'],
      { getContext: 1, toDataURL: 0, toBlob: 1 });
  };
  // Returned wrappers and scheduled callbacks belong to the context's realm.
  const owner = {
    resource(kind, state) { return new classes[kind](token, state); },
    array: ownerArray,
    floatArray(values) { return new OwnerFloat32Array(values); },
    intArray(values) { return new OwnerInt32Array(values); },
    uintArray(values) { return new OwnerUint32Array(values); },
    activeInfo(size, type, name) { return new WebGLActiveInfo(token, size, type, name); },
    precision(min, max, value) { return new WebGLShaderPrecisionFormat(token, min, max, value); },
    debugRendererInfo() { return createObject(debugRendererInfoPrototype); },
    lossExtension(s) {
      // Unlike GL resources this object remains usable after restoration.
      const extension = createObject(loseContextPrototype);
      const record = { __proto__: recordPrototype, kind: 'LoseContext', context: s };
      ops.op_native_webgl_metadata(extension, record, 1);
      setObjectRecord(extension, record);
      return extension;
    },
    present(s) {
      const epoch = s.epoch;
      scheduleMicrotask(() => {
        if (s.epoch !== epoch) return;
        s.presentQueued = false;
        present(s);
      });
    },
    lost(s, simulated) {
      const notify = () => {
        const event = new WebGLContextEvent('webglcontextlost', {
          cancelable: true, statusMessage: simulated ? '' : 'Native graphics context lost'
        });
        const canceled = !_domEventDispatch(s.canvas, event);
        // Restoration is forbidden until dispatch has finished, and cannot
        // override permanent losses such as a failed helper.
        s.restorable = simulated && canceled;
      };
      if (simulated) _scheduleAfter(0, notify);
      else scheduleMicrotask(notify);
    },
    restore(s) {
      s.restorePending = true;
      _scheduleAfter(0, () => {
        const fresh = startContext(s.canvas, s.node, s.webgl2, s.options, true);
        s.restorePending = false;
        if (!fresh) return;
        // Keep the context's private record stable across borrowed methods.
        assignRecord(s, fresh);
        _domEventDispatch(s.canvas, new WebGLContextEvent('webglcontextrestored', { cancelable: true }));
      });
    }
  };
  return function __obscuraCreateWebGL(canvas, options, webgl2) {
    if (typeof ops.op_native_webgl_create !== 'function') return null;
    if (options != null && typeof options !== 'object' && typeof options !== 'function') throw new TypeError('WebGL context attributes must be an object');
    const attributes = { __proto__: null, webgl2 };
    for (const name of ['alpha', 'depth', 'stencil', 'antialias', 'premultipliedAlpha', 'preserveDrawingBuffer', 'failIfMajorPerformanceCaveat', 'desynchronized']) {
      const value = options?.[name];
      if (value !== undefined) attributes[name] = !!value;
    }
    const powerPreference = options?.powerPreference;
    if (powerPreference !== undefined) attributes.powerPreference = String(powerPreference);
    const state = startContext(canvas, canvas._nid, webgl2, encodeOptions(attributes), false);
    if (!state) return null;
    return webgl2 ? new WebGL2RenderingContext(token, state) : new WebGLRenderingContext(token, state);
  };
  function startContext(canvas, node, webgl2, options, restoring) {
    let created;
    try { created = ops.op_native_webgl_create(node, _realmFrameId, options, restoring); }
    catch (_) { return null; }
    if (!created?.ok) {
      if (restoring) return null;
      const event = new WebGLContextEvent('webglcontextcreationerror', { statusMessage: created?.message || 'Native graphics unavailable' });
      canvas.dispatchEvent(event); return null;
    }
    const state = { __proto__: recordPrototype, canvas, node, webgl2, options, frameId: _realmFrameId, owner,
      attributes: created.attributes, initializing: true, lost: false, lossError: false, restorable: false,
      restorePending: false, errors: new Set(), next: { __proto__: recordPrototype }, epoch: {},
      divisors: webgl2 ? new Map() : null,
      vertexArray: null, defaultArray: webgl2 ? { __proto__: recordPrototype } : null,
      copyReadBuffer: null, copyWriteBuffer: null, feedbackBuffer: null, feedback: null, feedbackDefault: null,
      uniformBuffer: null, uniformBindings: webgl2 ? new Map() : null, uniformRanges: webgl2 ? new Map() : null,
      uniformBindingLimit: null, feedbackBindingLimit: null,
      arrayBuffer: null, elementBuffer: null, program: null, framebuffer: null, readFramebuffer: null, renderbuffer: null,
      textures: new Map(), cubes: new Map(), textures3d: webgl2 ? new Map() : null, textures2dArray: webgl2 ? new Map() : null,
      activeQueries: webgl2 ? new Map() : null, pixelStore: webgl2 ? new Map() : null,
      activeTexture: 0, attributesState: new Map(), enabledAttributes: new Set(),
      unpackFlip: false, unpackPremultiply: false, unpackColorSpace: 0x9244, packAlignment: 4, unpackAlignment: 4,
      presentQueued: false, debugRendererInfo: null };
    state.maxAttributes = parameter(state, 0x8869);
    state.maxTextureUnits = parameter(state, 0x8b4d);
    if (!state.maxAttributes || !state.maxTextureUnits || state.lost) { lose(state); return null; }
    state.initializing = false;
    return state;
  }
})();
