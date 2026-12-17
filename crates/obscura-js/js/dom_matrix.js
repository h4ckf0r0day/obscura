if (typeof DOMMatrix === 'undefined') {
  // Geometry uses double-precision, column-major matrices. is2D is tracked
  // separately because a 3D operation can leave all the 2D coefficients intact.
  const identity = [
    1, 0, 0, 0,
    0, 1, 0, 0,
    0, 0, 1, 0,
    0, 0, 0, 1,
  ];
  const aliases = ['a', 'b', 'c', 'd', 'e', 'f'];
  const affineIndices = [0, 1, 4, 5, 12, 13];
  const components = identity.map((_, i) => `m${(i >> 2) + 1}${(i & 3) + 1}`);
  const affineComponents = new Set(affineIndices);
  const degrees = Math.PI / 180;
  const quarterTurn = Math.PI / 2;

  function affine(a, b, c, d, e, f) {
    return [a, b, 0, 0, c, d, 0, 0, 0, 0, 1, 0, e, f, 0, 1];
  }

  function isIdentity(elements) {
    return elements === identity || elements.every((value, i) => value === identity[i]);
  }

  function product(left, right, is2D) {
    // Multiplication by identity should not spread NaN through zero weights.
    if (isIdentity(right)) return left.slice();
    if (isIdentity(left)) return right.slice();
    if (is2D) {
      // Ignore the fixed depth row and column, including with non-finite 2D inputs.
      const a = left[0], b = left[1], c = left[4], d = left[5], e = left[12], f = left[13];
      return affine(
        a * right[0] + c * right[1], b * right[0] + d * right[1],
        a * right[4] + c * right[5], b * right[4] + d * right[5],
        a * right[12] + c * right[13] + e, b * right[12] + d * right[13] + f,
      );
    }
    const result = new Array(16);
    for (let column = 0; column < 16; column += 4) {
      for (let row = 0; row < 4; row++) {
        result[column + row] = left[row] * right[column] +
          left[4 + row] * right[column + 1] +
          left[8 + row] * right[column + 2] +
          left[12 + row] * right[column + 3];
      }
    }
    return result;
  }

  function translation(x, y, z) {
    return [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, x, y, z, 1];
  }

  function scaling(x, y, z) {
    return [x, 0, 0, 0, 0, y, 0, 0, 0, 0, z, 0, 0, 0, 0, 1];
  }

  function rotation(x, y, z, angle) {
    if ((x === 0 && y === 0 && z === 0) || angle === 0) return identity;
    // Scale before normalizing so large finite axis coordinates cannot overflow.
    const max = Math.max(Math.abs(x), Math.abs(y), Math.abs(z));
    x /= max;
    y /= max;
    z /= max;
    const length = Math.hypot(x, y, z);
    x /= length;
    y /= length;
    z /= length;
    let cos, sin;
    if (angle % quarterTurn === 0) {
      // Avoid introducing residual coefficients for exact quarter turns.
      const quadrant = ((angle / quarterTurn) % 4 + 4) % 4;
      cos = [1, 0, -1, 0][quadrant];
      sin = [0, 1, 0, -1][quadrant];
    } else {
      cos = Math.cos(angle);
      sin = Math.sin(angle);
    }
    const t = 1 - cos;
    return [
      cos + x*x*t, y*x*t + z*sin, z*x*t - y*sin, 0,
      x*y*t - z*sin, cos + y*y*t, z*y*t + x*sin, 0,
      x*z*t + y*sin, y*z*t - x*sin, cos + z*z*t, 0,
      0, 0, 0, 1,
    ];
  }

  function skew(x, y) {
    return affine(1, Math.tan(y), Math.tan(x), 1, 0, 0);
  }

  function readDictionary(value) {
    if (value == null) return [identity, true];
    if (typeof value !== 'object' && typeof value !== 'function') {
      throw new TypeError('Expected a DOMMatrixInit dictionary');
    }
    // Read dictionary members in Web IDL order and convert each one once.
    const read = name => {
      const member = value[name];
      return member === undefined ? undefined : +member;
    };
    const legacy = aliases.map(read);
    const elements = identity.slice();
    for (const i of affineIndices) elements[i] = read(components[i]);
    const is2DMember = value.is2D;
    for (let i = 0; i < components.length; i++) {
      if (!affineComponents.has(i)) elements[i] = read(components[i]) ?? identity[i];
    }
    for (let i = 0; i < affineIndices.length; i++) {
      const index = affineIndices[i];
      const alias = legacy[i];
      const member = elements[index];
      if (member !== undefined && alias !== undefined && member !== alias &&
          !(Number.isNaN(member) && Number.isNaN(alias))) {
        throw new TypeError(`DOMMatrixInit ${aliases[i]} disagrees with ${components[index]}`);
      }
      elements[index] = member ?? alias ?? identity[index];
    }
    const affineOnly = elements.every((value, i) => affineComponents.has(i) || value === identity[i]);
    if (is2DMember && !affineOnly) throw new TypeError('A 2D matrix cannot have 3D components');
    const is2D = is2DMember === undefined ? affineOnly : !!is2DMember;
    return [is2D ? affine(...affineIndices.map(i => elements[i])) : elements, is2D];
  }

  function readSequence(values) {
    if (values.length === 6) return [affine(...values), true];
    if (values.length === 16) return [values, false];
    throw new TypeError('A matrix sequence must have 6 or 16 elements');
  }

  function readCss(source) {
    const parsed = __obscuraCore.ops.op_parse_dom_matrix(source);
    if (!parsed) throw new DOMException('Invalid CSS transform list', 'SyntaxError');
    let elements = identity;
    for (const {kind, values} of parsed.operations) {
      let next;
      switch (kind) {
        case 'matrix2d': next = affine(...values); break;
        case 'matrix3d': next = values; break;
        case 'translate': next = translation(...values); break;
        case 'scale': next = scaling(...values); break;
        case 'rotate': next = rotation(values[0], values[1], values[2], (values[3] % 360) * degrees); break;
        case 'skew': next = skew(values[0] * degrees, values[1] * degrees); break;
        case 'perspective':
          next = identity.slice();
          next[11] = values;
          break;
      }
      elements = product(elements, next, parsed.is_2d);
    }
    return [elements.slice(), parsed.is_2d];
  }

  function determinant([a, b, c, d, e, f, g, h, i, j, k, l, m, n, o, p], is2D) {
    if (is2D) return a * f - b * e;
    return (a*f - b*e) * (k*p - l*o) - (a*g - c*e) * (j*p - l*n) +
      (a*h - d*e) * (j*o - k*n) + (b*g - c*f) * (i*p - l*m) -
      (b*h - d*f) * (i*o - k*m) + (c*h - d*g) * (i*n - j*m);
  }

  function isSingular(elements, is2D) {
    const scaled = elements.slice();
    // Bound the determinant terms before using a roundoff bound. The bound
    // selects exact arithmetic and never rejects a small determinant itself.
    const columns = is2D ? 2 : 4;
    for (let column = 0; column < columns; column++) {
      const start = column * 4;
      const largest = Math.max(...elements.slice(start, start + 4).map(Math.abs));
      if (largest === 0) return true;
      for (let i = start; i < start + 4; i++) scaled[i] /= largest;
    }
    if (Math.abs(determinant(scaled, is2D)) > 128 * Number.EPSILON) return false;

    // Every finite double is an integer multiple of 2^-1074. Check the
    // determinant of those integers when cancellation can hide a zero.
    const bits = new DataView(new ArrayBuffer(8));
    const integers = elements.map(value => {
      bits.setFloat64(0, value);
      const raw = bits.getBigUint64(0);
      const exponent = (raw >> 52n) & 0x7ffn;
      const sign = raw >> 63n ? -1n : 1n;
      const fraction = raw & ((1n << 52n) - 1n);
      return exponent === 0n ? sign * fraction :
        sign * ((1n << 52n) | fraction) << (exponent - 1n);
    });
    return determinant(integers, is2D) === 0n;
  }

  function inverse(elements, is2D) {
    if (!elements.every(Number.isFinite) || isSingular(elements, is2D)) return null;
    // Gauss-Jordan elimination with pivoting on [matrix | identity].
    const rows = [0, 1, 2, 3].map(i => [
      elements[i], elements[4+i], elements[8+i], elements[12+i],
      identity[i], identity[4+i], identity[8+i], identity[12+i],
    ]);
    for (let i = 0; i < 4; i++) {
      let pivot = i;
      for (let j = i + 1; j < 4; j++) {
        if (Math.abs(rows[j][i]) > Math.abs(rows[pivot][i])) pivot = j;
      }
      if (!Number.isFinite(rows[pivot][i]) || rows[pivot][i] === 0) return null;
      [rows[i], rows[pivot]] = [rows[pivot], rows[i]];
      const divisor = rows[i][i];
      for (let column = i; column < 8; column++) rows[i][column] /= divisor;
      for (let row = 0; row < 4; row++) {
        const factor = rows[row][i];
        if (row === i || factor === 0) continue;
        for (let column = i; column < 8; column++) rows[row][column] -= factor * rows[i][column];
      }
    }
    return identity.map((_, i) => rows[i & 3][4 + (i >> 2)]);
  }

  const Matrix = class DOMMatrix {
    #elements;
    #is2D;

    constructor(init = undefined) {
      if (init === undefined) {
        this.#elements = identity.slice();
        this.#is2D = true;
      } else if (typeof init === 'object' && init !== null && #elements in init) {
        this.#elements = init.#elements.slice();
        this.#is2D = init.#is2D;
      } else if (init != null && typeof init !== 'string' && init[Symbol.iterator] != null) {
        [this.#elements, this.#is2D] = readSequence(Array.from(init, value => +value));
      } else {
        [this.#elements, this.#is2D] = readCss(`${init}`);
      }
    }

    static fromMatrix(other = undefined) {
      const result = new Matrix();
      const [elements, is2D] = readDictionary(other);
      result.#elements = elements === identity ? identity.slice() : elements;
      result.#is2D = is2D;
      return result;
    }

    static fromFloat32Array(values) {
      if (typedArrayName.call(values) !== 'Float32Array') throw new TypeError('Expected a Float32Array');
      return Matrix.#fromSequence(values);
    }

    static fromFloat64Array(values) {
      if (typedArrayName.call(values) !== 'Float64Array') throw new TypeError('Expected a Float64Array');
      return Matrix.#fromSequence(values);
    }

    static #fromSequence(values) {
      const length = typedArrayLength.call(values);
      if (length !== 6 && length !== 16) throw new TypeError('A matrix sequence must have 6 or 16 elements');
      const elements = new Array(length);
      for (let i = 0; i < length; i++) elements[i] = values[i];
      const result = new Matrix();
      [result.#elements, result.#is2D] = readSequence(elements);
      return result;
    }

    get is2D() { return this.#is2D; }
    get isIdentity() { return isIdentity(this.#elements); }

    toJSON() {
      const elements = this.#elements;
      const result = {};
      aliases.forEach((name, i) => { result[name] = elements[affineIndices[i]]; });
      components.forEach((name, i) => { result[name] = elements[i]; });
      result.is2D = this.#is2D;
      result.isIdentity = isIdentity(elements);
      return result;
    }

    #result(inPlace) { return inPlace ? this : new Matrix(this); }

    #post(elements, is2D) {
      this.#is2D &&= is2D;
      this.#elements = product(this.#elements, elements, this.#is2D);
      return this;
    }

    #multiply(inPlace, pre, other) {
      const [elements, is2D] = readDictionary(other);
      const result = this.#result(inPlace);
      if (!pre) return result.#post(elements, is2D);
      result.#is2D &&= is2D;
      result.#elements = product(elements, result.#elements, result.#is2D);
      return result;
    }
    multiply(other = undefined) { return this.#multiply(false, false, other); }
    multiplySelf(other = undefined) { return this.#multiply(true, false, other); }
    preMultiplySelf(other = undefined) { return this.#multiply(true, true, other); }

    #translate(inPlace, x = 0, y = 0, z = 0) {
      x = +x; y = +y; z = +z;
      return this.#result(inPlace).#post(translation(x, y, z), z === 0);
    }
    translate(...args) { return this.#translate(false, ...args); }
    translateSelf(...args) { return this.#translate(true, ...args); }

    #scale(inPlace, x = 1, y = undefined, z = 1, ox = 0, oy = 0, oz = 0) {
      x = +x; y = y === undefined ? x : +y; z = +z;
      ox = +ox; oy = +oy; oz = +oz;
      const result = this.#result(inPlace);
      if (ox !== 0 || oy !== 0 || oz !== 0) result.#post(translation(ox, oy, oz), oz === 0);
      result.#post(scaling(x, y, z), z === 1);
      if (ox !== 0 || oy !== 0 || oz !== 0) result.#post(translation(-ox, -oy, -oz), oz === 0);
      return result;
    }
    scale(...args) { return this.#scale(false, ...args); }
    scaleSelf(...args) { return this.#scale(true, ...args); }
    scale3dSelf(scale = 1, ox = 0, oy = 0, oz = 0) {
      scale = +scale;
      return this.#scale(true, scale, scale, scale, ox, oy, oz);
    }

    #rotate(inPlace, x = 0, y, z) {
      x = +x;
      if (y === undefined && z === undefined) { z = x; x = 0; }
      y = y === undefined ? 0 : +y;
      z = z === undefined ? 0 : +z;
      const result = this.#result(inPlace);
      if (z !== 0) result.#post(rotation(0, 0, 1, (z % 360) * degrees), true);
      if (y !== 0) result.#post(rotation(0, 1, 0, (y % 360) * degrees), false);
      if (x !== 0) result.#post(rotation(1, 0, 0, (x % 360) * degrees), false);
      return result;
    }
    rotate(...args) { return this.#rotate(false, ...args); }
    rotateSelf(...args) { return this.#rotate(true, ...args); }
    rotateAxisAngleSelf(x = 0, y = 0, z = 0, angle = 0) {
      x = +x; y = +y; z = +z; angle = +angle;
      return this.#post(rotation(x, y, z, (angle % 360) * degrees), x === 0 && y === 0);
    }
    rotateFromVectorSelf(x = 0, y = 0) {
      x = +x; y = +y;
      const angle = x === 0 && y === 0 ? 0 : Math.atan2(y, x);
      return this.#post(rotation(0, 0, 1, angle), true);
    }
    skewXSelf(angle = 0) { return this.#post(skew(+angle * degrees, 0), true); }
    skewYSelf(angle = 0) { return this.#post(skew(0, +angle * degrees), true); }

    #invert(inPlace) {
      const result = this.#result(inPlace);
      const elements = inverse(result.#elements, result.#is2D);
      if (elements === null) {
        result.#elements = new Array(16).fill(NaN);
        result.#is2D = false;
      } else {
        result.#elements = elements;
      }
      return result;
    }
    inverse() { return this.#invert(false); }
    invertSelf() { return this.#invert(true); }

    setMatrixValue(transformList) {
      void this.#elements;
      if (arguments.length === 0) throw new TypeError('setMatrixValue requires a transform list');
      const [elements, is2D] = readCss(`${transformList}`);
      this.#elements = elements;
      this.#is2D = is2D;
      return this;
    }

    transformPoint(point = {}) {
      void this.#elements;
      if (point == null) point = {};
      if (typeof point !== 'object' && typeof point !== 'function') {
        throw new TypeError('Expected a DOMPointInit dictionary');
      }
      const coordinate = (name, fallback) => {
        const value = point[name];
        return value === undefined ? fallback : +value;
      };
      const pw = coordinate('w', 1);
      const px = coordinate('x', 0);
      const py = coordinate('y', 0);
      const pz = coordinate('z', 0);
      const m = this.#elements;
      if (this.#is2D) {
        return new Point(m[0]*px + m[4]*py + m[12]*pw, m[1]*px + m[5]*py + m[13]*pw, pz, pw);
      }
      const row = i => m[i]*px + m[4+i]*py + m[8+i]*pz + m[12+i]*pw;
      return new Point(row(0), row(1), row(2), row(3));
    }

    static {
      const defineComponent = (name, i) => {
        Object.defineProperty(this.prototype, name, {
          configurable: true, enumerable: true,
          get() { return this.#elements[i]; },
          set(value) {
            void this.#elements;
            value = +value;
            this.#elements[i] = value;
            if (!affineComponents.has(i) && value !== identity[i]) this.#is2D = false;
          },
        });
      };
      components.forEach(defineComponent);
      aliases.forEach((name, i) => defineComponent(name, affineIndices[i]));
      for (const name of ['is2D', 'isIdentity']) {
        Object.defineProperty(this.prototype, name, {enumerable: true});
      }
      Object.defineProperty(this.prototype, Symbol.toStringTag, {
        configurable: true, value: 'DOMMatrix',
      });

      // Cloning now needs to copy the private components instead of the
      // enumerable fields on the old identity shim.
      globalThis.__obscura_clone_hooks ||= {};
      globalThis.__obscura_clone_hooks.DOMMatrix = (source, seen) => {
        if (!(#elements in source)) return;
        const clone = new Matrix(source);
        seen.set(source, clone);
        return clone;
      };
    }
  };

  const Point = DOMPoint;
  const typedArray = Object.getPrototypeOf(Float32Array.prototype);
  const typedArrayName = Object.getOwnPropertyDescriptor(typedArray, Symbol.toStringTag).get;
  const typedArrayLength = Object.getOwnPropertyDescriptor(typedArray, 'length').get;
  globalThis.DOMMatrix = Matrix;
}
