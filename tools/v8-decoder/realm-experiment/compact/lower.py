"""Compile the pinned uncompressed V8 context. No native code is executed."""
from dataclasses import dataclass

if not __debug__:
    raise SystemExit("Run Python without -O, -OO or PYTHONOPTIMIZE.")


def require(ok, message):
    if not ok:
        raise ValueError(message)


class Opcodes:
    # serializer-deserializer.h, pinned by compact.py for the selected checkout.
    raw, repeat, variable = 1, 2, 18

    def __init__(self):
        names = """
            NewObject _ _ _ Backref ReadOnlyHeapRef StartupObjectCache RootArray
            AttachedReference SharedHeapObjectCache Nop Synchronize VariableRepeatRoot
            OffHeapBackingStore OffHeapResizableBackingStore EmbedderFieldsData
            ApiWrapperFieldsData VariableRawData ApiReference ExternalReference
            SandboxedApiReference SandboxedExternalReference SandboxedRawExternalReference
            ClearedWeakReference WeakPrefix RegisterPendingForwardRef ResolvePendingForwardRef
            NewContextlessMetaMap NewContextfulMetaMap ExtendedMapBitFieldEx
            IndirectPointerPrefix InitializeSelfIndirectPointer AllocateJSDispatchEntry
            JSDispatchEntry ProtectedPointerPrefix
        """.split()
        self.tag = {name: i for i, name in enumerate(names) if name != "_"}
        self.tag.update(RootArrayConstants=64, FixedRawData=96, FixedRepeatRoot=128, HotObject=144)
        widths = {"NewObject":4, "RootArrayConstants":32, "FixedRawData":32,
                  "FixedRepeatRoot":16, "HotObject":8}
        self.family = {code+i:name for name,code in self.tag.items()
                       for i in range(widths.get(name, 1))}


op = Opcodes()


@dataclass(frozen=True)
class Body:
    slots: int
    codes: tuple
    meta: bool


class Walker:
    """Model slot widths and recursive byte consumption. Do not instantiate objects."""
    def __init__(self, buf, op):
        self.buf, self.op, self.pos = buf, op, 0
        self.bodies = []

    def take(self, size):
        start = self.pos
        require(0 <= size <= len(self.buf) - start, "truncated context")
        self.pos += size
        return self.buf[start:self.pos]

    def peek(self):
        require(self.pos < len(self.buf), "missing opcode")
        return self.buf[self.pos]

    def uint30(self):
        return int.from_bytes(self.take((self.peek() & 3) + 1), "little") >> 2

    def read(self):
        tag = self.take(1)[0]
        name = self.op.family.get(tag)
        if name in ("NewObject", "NewContextlessMetaMap", "NewContextfulMetaMap"):
            slots = self.uint30()
            require(1 <= slots <= 65535, "unsupported allocation size")
            meta = name != "NewObject"
            if meta:
                self.uint30()
            else:
                require(self.read() == 1, "invalid map width")
            remaining = slots - 1
            codes = []
            while remaining > 0:
                codes.append(self.peek())
                remaining -= self.read()
            require(remaining == 0, "body slot overflow")
            self.bodies.append(Body(slots, tuple(codes), meta))
            return 1
        if name in ("Backref", "ReadOnlyHeapRef", "StartupObjectCache", "RootArray",
                    "AttachedReference", "SharedHeapObjectCache", "ApiReference",
                    "ExternalReference", "ResolvePendingForwardRef", "JSDispatchEntry"):
            self.uint30()
            if name == "ReadOnlyHeapRef":
                self.uint30()
            return int(name != "ResolvePendingForwardRef")
        if name in ("VariableRepeatRoot", "FixedRepeatRoot"):
            n = (self.op.variable + self.uint30() if name == "VariableRepeatRoot"
                 else self.op.repeat + tag - self.op.tag[name])
            self.take(1)
            return n
        if name in ("OffHeapBackingStore", "OffHeapResizableBackingStore"):
            size = int.from_bytes(self.take(4), "little")
            if name == "OffHeapResizableBackingStore":
                self.take(4)
            self.take(size)
            return 0
        if name in ("ClearedWeakReference", "RegisterPendingForwardRef", "RootArrayConstants", "HotObject"):
            return 1
        if name == "WeakPrefix":
            return 0
        if name == "ExtendedMapBitFieldEx":
            self.take(1)
            return 0
        if name == "AllocateJSDispatchEntry":
            self.uint30()
            require(self.read() == 1, "invalid dispatch code")
            return 1
        if name in ("VariableRawData", "FixedRawData"):
            n = self.uint30() if name == "VariableRawData" else self.op.raw + tag - self.op.tag[name]
            self.take(8 * n)
            return n
        raise ValueError(f"unsupported tag at offset {self.pos-1}: {name or tag}")

    def walk(self):
        require(self.read() == 1, "missing context root")
        while self.peek() != self.op.tag["Synchronize"]:
            require(self.op.family.get(self.peek()) == "NewObject", "unexpected deferred object")
            require(self.read() == 1, "invalid deferred root")
        self.take(1)
        require(all(c == self.op.tag["Nop"] for c in self.buf[self.pos:]),
                "unsupported embedder data or tail")
        return self.bodies


class Compiler(Walker):
    """Lower recursive values to ordered allocations, writes and postprocessing."""

    def compile(self, body):
        self.n = len(body)
        self.count = 0
        self.hot = [None] * 8
        self.next_hot = 0
        self.fields = []
        self.program = []
        self.ctx = {}
        self.literal = {}
        self.dispatch = 0
        root = self.value()
        while self.peek() != op.tag['Synchronize']:
            require(op.family[self.peek()] == 'NewObject', 'expected a deferred allocation')
            self.value()
        self.flush()
        self.emit(0)
        require(self.count == self.n and self.n + len(self.ctx) < 32768 and (len(self.literal) < 32768), 'reference or literal table exceeds 15 bits')
        require(min(self.program) >= 0 and max(self.program) <= 65535, 'instruction operand exceeds 16 bits')
        return root

    def flush(self):
        if self.fields:
            self.emit(1, self.host, self.off, len(self.fields), *self.fields)
            self.fields = []

    def emit(self, key, *args):
        self.program.extend([key, *args])

    def field(self, host, off, val):
        if self.fields and (self.host != host or self.off + len(self.fields) != off):
            self.flush()
        self.host, self.off = (host, off - len(self.fields))
        self.fields.append(val)

    def hot_add(self, index):
        self.hot[self.next_hot] = index
        self.next_hot = (self.next_hot + 1) % 8
        return index

    def cell(self, *key):
        return self.ctx.setdefault(key, self.n + len(self.ctx))

    def raw(self, v):
        return 32768 + self.literal.setdefault(v, len(self.literal))

    def value(self):
        tag = self.take(1)[0]
        name = op.family[tag]
        if name == 'RootArrayConstants':
            return self.cell(0, tag - op.tag[name])
        if name == 'RootArray':
            return self.hot_add(self.cell(0, self.uint30()))
        if name == 'StartupObjectCache':
            return self.cell(1, self.uint30())
        if name == 'SharedHeapObjectCache':
            return self.cell(2, self.uint30())
        if name == 'AttachedReference':
            return self.cell(3, self.uint30())
        if name == 'ReadOnlyHeapRef':
            return self.cell(4, self.uint30(), self.uint30())
        if name == 'HotObject':
            obj = self.hot[tag - op.tag[name]]
            require(obj is not None, 'uninitialized hot slot')
            return obj
        if name == 'Backref':
            obj = self.uint30()
            require(obj < self.count, 'invalid object reference')
            return self.hot_add(obj)
        require(name in ('NewObject', 'NewContextfulMetaMap'), 'invalid operand')
        size = self.uint30()
        meta = name != 'NewObject'
        if meta:
            map_index = self.uint30()
        else:
            map_index = self.value()
        self.flush()
        host = self.count
        self.count += 1
        space = 1 if meta else tag
        require(space in [1, 3], 'unexpected allocation space')
        self.emit(3 if meta else 2 if space == 1 else 4, size, map_index)
        off = 1
        while off < size:
            start = self.pos
            code = self.peek()
            kind = op.family[code]
            if kind in ('FixedRepeatRoot', 'VariableRepeatRoot'):
                self.take(1)
                n = op.repeat + code - op.tag[kind] if kind == 'FixedRepeatRoot' else op.variable + self.uint30()
                x = self.cell(0, self.take(1)[0])
                for i in range(n):
                    self.field(host, off + i, x)
                off += n
            elif kind in ('FixedRawData', 'VariableRawData'):
                self.take(1)
                n = op.raw + code - op.tag[kind] if kind == 'FixedRawData' else self.uint30()
                for i in range(n):
                    self.field(host, off + i, self.raw(int.from_bytes(self.take(8), 'little')))
                off += n
            elif kind in ('AllocateJSDispatchEntry', 'JSDispatchEntry'):
                self.take(1)
                index = self.uint30()
                if kind == 'AllocateJSDispatchEntry':
                    require(op.family[self.peek()] == 'StartupObjectCache', 'expected a startup cache entry for dispatch')
                    self.take(1)
                    self.uint30()
                    self.dispatch += 1
                else:
                    require(index < self.dispatch, 'unknown dispatch id')
                self.flush()
                self.emit(7 if kind == 'AllocateJSDispatchEntry' else 8, host, off, start + 1 & 65535, start + 1 >> 16)
                off += 1
            elif kind == 'WeakPrefix':
                self.take(1)
                self.flush()
                if op.family[self.peek()] == 'RegisterPendingForwardRef':
                    self.take(1)
                    self.emit(10, host, off)
                else:
                    x = self.value()
                    self.emit(9, host, off, x)
                off += 1
            elif kind in ('RegisterPendingForwardRef', 'ResolvePendingForwardRef', 'ClearedWeakReference', 'ExtendedMapBitFieldEx', 'OffHeapBackingStore', 'ApiReference'):
                n = super().read()
                self.flush()
                self.emit(6, host, off, start & 65535, start >> 16)
                off += n
            else:
                x = self.value()
                self.field(host, off, x)
                off += 1
        require(off == size, 'unexpected object width')
        self.flush()
        self.emit(5, host, space)
        return host

def generate(buf, out):
    """Pack host and slot operands into implicit construction stack positions."""
    bodies = Walker(buf, op).walk()
    require(1 <= len(bodies) < 32768 and sum((b.slots for b in bodies)) <= 2000000, 'unsupported context graph')
    c = Compiler(buf, op)
    root = c.compile(bodies)
    tables = [sorted((key for key in c.ctx if key[0] == kind)) for kind in range(5)]
    ref = {i: i for i in range(c.n)}
    for table in tables[:4]:
        for key in table:
            ref[c.ctx[key]] = len(ref)
    # Only raw bits and immutable heap values can live outside the handle table.
    constants = [k for k in tables[0] if k[1] < 32]
    imm = {c.ctx[key]: 32768 + len(c.literal) + i for i, key in enumerate(constants + tables[4])}
    require(max(imm.values()) < 65536 and max(ref.values()) < 32768, 'packed literal or index overflow')

    def field(x):
        if x >= 32768:
            return x
        return imm[x] if x in imm else ref[x]
    tape = []
    depth = 0
    stack = []
    host = 0
    p = iter(c.program)
    # Action 5 disappears from the tape. The reader postprocesses the
    # object as soon as its final body slot is filled.
    for act in p:
        if act == 0:
            require(not stack and host == c.n, 'unclosed allocation stack')
            tape.append(0)
            break
        if act in (2, 3, 4):
            size = next(p)
            if size >= 4096:
                tape.extend([act << 12, size])
            else:
                tape.append(act << 12 | size)
            m = next(p)
            tape.append(m if act == 3 else ref[m])
            stack.append([host, 1, size, 3 if act == 4 else 1])
            host += 1
            depth = max(depth, len(stack))
        elif act == 5:
            who, off, size, space = stack.pop()
            require((next(p), next(p)) == (who, space) and size == off, 'postprocessing order mismatch')
        else:
            top = stack[-1]
            require((next(p), next(p)) == tuple(top[:2]) and top[1] < top[2], 'unexpected host or offset')
            if act == 1:
                n = next(p)
                if n >= 4096:
                    tape.extend([act << 12, n])
                else:
                    tape.append(act << 12 | n)
                tape.extend((field(next(p)) for _ in range(n)))
            elif act in (6, 7, 8):
                lo, hi = (next(p), next(p))
                tape.extend([act << 12 | hi, lo])
                kind = op.family[buf[lo + (hi << 16)]] if act == 6 else ''
                n = int(kind not in ('ResolvePendingForwardRef', 'OffHeapBackingStore', 'ExtendedMapBitFieldEx'))
            elif act == 9:
                tape.extend([act << 12, ref[next(p)]])
                n = 1
            else:
                require(act == 10, 'unsupported action')
                tape.append(act << 12)
                n = 1
            top[1] += n
        require(not stack or stack[-1][1] <= stack[-1][2], 'field run overflows object')
    require(depth <= 256, 'context nesting exceeds stack limit')
    require(not list(p) and max(tape) <= 65535 and (len(tape) > 0), 'incomplete or oversized tape')

    def array(kind, name, values):
        require(values, f"empty {name} table")
        rows = (','.join(map(str, values[i:i + 24])) + ',\n' for i in range(0, len(values), 24))
        return 'static constexpr ' + kind + ' ' + name + '[] = {\n' + ''.join(rows) + '};\n'

    metadata = dict(kDepth=depth, kObjectCount=c.count, kRefCount=len(ref),
                    kDispatchCount=c.dispatch, kFinalPosition=c.pos,
                    kResult=root, kLiteralCount=len(c.literal) + len(imm))
    src = ''.join(f'static constexpr size_t {k}={v};\n' for k, v in metadata.items())
    src += array('uint8_t', 'kMatch', buf)
    src += array('uint16_t', 'kPlan', tape)
    src += array('Address', 'kRaw', [str(x) + 'ULL' for x in c.literal])
    for name, table in zip(('kRoots', 'kStartup', 'kShared', 'kAttached', 'kConstants'), tables[:4] + [constants]):
        src += array('uint32_t', name, [key[1] for key in table])
    src += 'struct ReadOnlyCell { uint32_t page, offset; };\n'
    src += array('ReadOnlyCell', 'kReadOnlyCells', ['{' + str(p) + ',' + str(off) + '}' for _, p, off in tables[4]])
    (out / 'plan.inc').write_text(src)
