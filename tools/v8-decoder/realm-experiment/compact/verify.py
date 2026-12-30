"""Independent symbolic validation for compact V8 context plans."""
from collections import Counter
from hashlib import sha256
import re
from struct import pack, unpack_from



def require(condition, *why):
    if not condition:
        raise ValueError(*why)


def context(blob):
    require(unpack_from('<I', blob)[0] == 2, 'expected exactly two contexts')
    require(blob[16:80].split(b'\x00')[0] == b'15.0.245.2-rusty', 'V8 version')
    start, = unpack_from('<I', blob, 92)
    end, = unpack_from('<Q', blob, len(blob) - 8)
    size, = unpack_from('<I', blob, start + 4)
    require(100 < start < end < len(blob) and start + 8 + size == end, 'bad context size')
    return blob[start + 8:end]


def original(data, corrupt_hot=False):
    """Interpret the pinned V8 bytecodes without consulting the generated arrays."""
    pos = 0
    n = 0
    saved = []
    pending = []
    active = 0
    dispatch = 0
    out = []
    counts = Counter()

    def take(k):
        nonlocal pos
        require(pos + k <= len(data), 'truncated', pos)
        pos += k
        return data[pos - k:pos]

    def byte():
        return take(1)[0]

    def uint():
        first = byte()
        return first >> 2 | int.from_bytes(take(first & 3), 'little') << 6

    def operand():
        nonlocal n, dispatch, active
        tag = byte()
        if tag in (4, 7):
            value = uint()
            if tag == 4:
                require(value < n, 'forward backref')
            obj = ('object' if tag == 4 else 'root', value)
            saved.append(obj)
            return obj
        if 144 <= tag <= 151:
            slot = tag - 144
            require(slot < len(saved), 'uninitialized hot slot')
            counts['hot_reads'] += 1
            # Latest ring insertion with this absolute slot modulo eight.
            index = len(saved) - 1 - (len(saved) - 1 - slot) % 8
            if corrupt_hot and index >= 8 and (saved[index] != saved[index - 8]):
                index -= 8
            return saved[index]
        if tag == 5:
            return ('readonly', uint(), uint())
        if tag in (6, 8, 9):
            return ({6: 'startup', 8: 'attached', 9: 'shared'}[tag], uint())
        if 64 <= tag <= 95:
            return ('root', tag - 64)
        require(tag in (1, 3, 28), 'unknown operand', tag, pos - 1)
        size = uint()
        kind = 1 if tag == 28 else tag
        map_ref = ('meta', uint()) if tag == 28 else operand()
        host = n
        n += 1
        out.append(('alloc', host, kind, size, map_ref))
        i = 1
        while i < size:
            weak = data[pos] == 24
            if weak:
                byte()
            offset = pos
            op = data[pos]
            if weak:
                require(op in (1, 3, 4, 5, 6, 7, 8, 9, 25) or 144 <= op <= 151, 'invalid weak', pos)
            if op == 17 or 96 <= op < 128:
                byte()
                length = uint() if op == 17 else op - 95
                for j in range(length):
                    out.append(('raw', host, i + j, take(8)))
                i += length
            elif op == 12 or 128 <= op < 144:
                byte()
                length = 18 + uint() if op == 12 else op - 126
                root = ('root', byte())
                for j in range(length):
                    out.append(('store', host, i + j, root, False))
                i += length
            elif op in (13, 18, 23, 25, 26, 29, 32, 33):
                byte()
                if op == 13:
                    out.append(('buffer', host, i, offset, take(int.from_bytes(take(4), 'little'))))
                if op == 18:
                    out.append(('api', host, i, offset, uint()))
                if op == 23:
                    out.append(('cleared', host, i, offset))
                if op == 25:
                    pending.append((host, i, weak))
                    active += 1
                    out.append(('register', host, i, weak, len(pending) - 1, None if weak else offset))
                if op == 26:
                    k = uint()
                    require(k < len(pending) and pending[k] is not None, 'invalid pending index')
                    out.append(('resolve', host, i, offset, k, pending[k]))
                    pending[k] = None
                    active -= 1
                    if not active:
                        pending.clear()
                if op == 29:
                    require(i == 1, 'extended map field offset')
                    out.append(('extended', host, i, offset, byte()))
                if op == 32:
                    argc = uint()
                    require(byte() == 6, 'dispatch not startup cache')
                    out.append(('new_dispatch', host, i, offset + 1, dispatch, argc, uint()))
                    dispatch += 1
                if op == 33:
                    entry = uint()
                    require(entry < dispatch, 'invalid dispatch ref')
                    out.append(('dispatch', host, i, offset + 1, entry))
                i += int(op not in (13, 26, 29))
            else:
                result = operand()
                out.append(('store', host, i, result, weak))
                i += 1
        require(i == size, 'slot overflow', host, i, size)
        out.append(('post', host, kind))
        return ('object', host)
    result = operand()
    while data[pos] != 11:
        require(data[pos] in (1, 3), 'invalid deferred tag')
        operand()
        counts['deferred'] += 1
    require(not pending and (not active), 'unresolved forward references')
    require(all((b == 10 for b in data[pos + 1:])), 'unsupported postamble')
    counts['hot_updates'] = len(saved)
    out.append(('return', result, pos, n, dispatch))
    return (out, counts)
TABLES = (('Roots', 'root'), ('Startup', 'startup'), ('Shared', 'shared'), ('Attached', 'attached'))


def parse(path):
    source = path.read_text()
    a = {k: int(v) for k, v in re.findall('static constexpr size_t k(\\w+)=(\\d+);', source)}
    for k, bits in [('Match', 8), ('Plan', 16), ('Raw', 64), ('Constants', 32), ('ReadOnlyCells', 32)] + [(k, 32) for k, _ in TABLES]:
        typ = {'Raw': 'Address', 'ReadOnlyCells': 'ReadOnlyCell'}.get(k, f'uint{bits}_t')
        m = re.search('static constexpr ' + typ + ' k' + k + '\\[\\]\\s*=\\s*\\{(.*?)\\};', source, re.S)
        require(m, 'missing array', k)
        body = ''.join(m[1].split())
        if k == 'ReadOnlyCells':
            items = re.findall('\\{(\\d+),(\\d+)\\},', body)
            require(body == ''.join(('{' + page + ',' + off + '},' for page, off in items)), 'bad entries', k)
            values = [(int(x), int(y)) for x, y in items]
            require(all((max(v) < 1 << bits for v in values)), 'width', k)
        else:
            suffix = 'ULL' if k == 'Raw' else ''
            parts = re.findall('(\\d+)' + suffix + ',', body)
            require(body == ''.join((i + suffix + ',' for i in parts)), 'bad entries', k)
            values = list(map(int, parts))
            require(all((v < 1 << bits for v in values)), 'width', k)
        a[k] = values
    return a


def replay(data, a, expected):
    """Walk the emitted 16-bit tape and compare each effect in order."""
    require(data == bytes(a['Match']), 'payload mismatch')
    count = a['ObjectCount']
    refs = [None] * count
    for key, label in TABLES:
        require(sorted(set(a[key])) == a[key], 'noncanonical external table', key)
        refs.extend(((label, k) for k in a[key]))
    require(1 <= a['Depth'] <= 256, 'frame stack limit')
    require(len(refs) == a['RefCount'] < 32768, 'reference table size')
    require(a['Constants'] == [k for k in a['Roots'] if k < 32], 'constant root list')
    require(all((x < 2 for x in a['Attached'])), 'unknown attached id')
    literals = [('word', pack('<Q', word)) for word in a['Raw']]
    literals.extend((('root', r) for r in a['Constants']))
    literals.extend((('readonly', page, off) for page, off in a['ReadOnlyCells']))
    require(len(literals) == a['LiteralCount'] == len(set(literals)) <= 32768, 'literal table size')
    tape = a['Plan']
    stack = []
    depth = allocs = ip = event = dispatch = forwards = 0
    pending = {}
    stats = Counter()
    mutations = {}
    seen_literals = set()
    seen_refs = set()

    def emit(*actual):
        nonlocal event
        if actual != expected[event]:
            raise ValueError(f'tape word {ip}, event {event}: {str(actual)[:140]} != {str(expected[event])[:140]}')
        event += 1

    def ref(k):
        if k >= count:
            seen_refs.add(k)
        require(k < len(refs) and refs[k] is not None, 'forward/invalid reference', k, ip)
        return refs[k]

    def word():
        nonlocal ip
        ip += 1
        return tape[ip - 1]

    def uint(at):
        length = (data[at] & 3) + 1
        v, = unpack_from('<I', data, at)
        return ((v & (1 << length * 8) - 1) >> 2, at + length)
    while True:
        instr = ip
        op, arg = divmod(word(), 4096)
        stats['action_' + str(op)] += 1
        if op == 0:
            require(arg == 0 and (not stack) and (ip == len(tape)), 'bad termination')
            require(count == allocs and depth == a['Depth'], 'depth/allocations', depth, allocs)
            require(not pending and (not forwards) and (dispatch == a['DispatchCount']), 'pending/counters')
            require(a['Result'] < count, 'root not an object')
            emit('return', ref(a['Result']), a['FinalPosition'], allocs, dispatch)
            require(event == len(expected), 'missing events')
            spare = [v for i, v in enumerate(literals) if i not in seen_literals]
            require(all((v[0] == 'root' and refs.index(v) in seen_refs for v in spare)), 'unused literals', spare[:8])
            stats['map_only_root_literals'] = len(spare)
            unused = [refs[i] for i in range(count, len(refs)) if i not in seen_refs]
            require(all((k[0] == 'root' and k[1] in a['Constants'] for k in unused)), 'unused nonconstant references')
            stats['redundant_root_refs'] = len(unused)
            return (stats, mutations)
        if op in (1, 2, 3, 4):
            if not arg:
                mutations.setdefault('extended_width', ip)
                arg = word()
                require(arg >= 4096, 'noncanonical width')
                stats['extended_width'] += 1
            else:
                mutations.setdefault('width_' + str(op), instr)
        if op in (2, 3, 4):
            mutations.setdefault('map_' + str(op), ip)
            token = word()
            source = ('meta', token) if op == 3 else ref(token)
            space = 3 if op == 4 else 1
            emit('alloc', allocs, space, arg, source)
            refs[allocs] = ('object', allocs)
            stack.append([allocs, 1, arg, space, allocs if op == 3 else token])
            allocs += 1
            depth = max(depth, len(stack))
            require(depth <= a['Depth'], 'stack overflow')
            taken = 0
        else:
            host, slot, size, space, _ = stack[-1]
            require(slot < size, 'outside host')
            taken = 1
            if op == 1:
                taken = arg
                for delta in range(arg):
                    k = word()
                    if k < 32768:
                        v = ref(k)
                    else:
                        seen_literals.add(k - 32768)
                        v = literals[k - 32768]
                        stats['literal_' + v[0]] += 1
                    mutations.setdefault('source_' + v[0], ip - 1)
                    if v[0] == 'word':
                        emit('raw', host, slot + delta, v[1])
                    else:
                        emit('store', host, slot + delta, v, False)
            elif op in (6, 7, 8):
                mutations.setdefault('source_hi_' + str(op), instr)
                mutations.setdefault('source_lo_' + str(op), ip)
                at = arg << 16 | word()
                require(at < len(data), 'offset outside snapshot')
                if op == 6:
                    tag = data[at]
                    if tag == 13:
                        size_bytes, = unpack_from('<I', data, at + 1)
                        emit('buffer', host, slot, at, data[at + 5:at + 5 + size_bytes])
                        taken = 0
                    elif tag == 18:
                        emit('api', host, slot, at, uint(at + 1)[0])
                    elif tag == 23:
                        emit('cleared', host, slot, at)
                    elif tag == 25:
                        pending[forwards] = (host, slot, False)
                        emit('register', host, slot, False, forwards, at)
                        forwards += 1
                    elif tag == 26:
                        k = uint(at + 1)[0]
                        emit('resolve', host, slot, at, k, pending.pop(k))
                        if not pending:
                            forwards = 0
                        taken = 0
                    elif tag == 29:
                        emit('extended', host, slot, at, data[at + 1])
                        taken = 0
                    else:
                        raise ValueError('unknown delegated opcode', tag, at)
                elif op == 7:
                    argc, offset = uint(at)
                    require(at and data[at - 1] == 32 and (data[offset] == 6), 'dispatch source')
                    emit('new_dispatch', host, slot, at, dispatch, argc, uint(offset + 1)[0])
                    dispatch += 1
                else:
                    k = uint(at)[0]
                    require(at and data[at - 1] == 33 and (k < dispatch), 'dispatch identity')
                    emit('dispatch', host, slot, at, k)
            elif op == 9:
                require(arg == 0, 'weak operand')
                mutations.setdefault('weak_ref', ip)
                emit('store', host, slot, ref(word()), True)
            elif op == 10:
                require(arg == 0, 'weak forward operand')
                mutations.setdefault('weak_forward', instr)
                pending[forwards] = (host, slot, True)
                emit('register', host, slot, True, forwards, None)
                forwards += 1
            else:
                raise ValueError('unknown tape operation', op)
        stack[-1][1] += taken
        host, next_slot, size, space, map_id = stack[-1]
        require(next_slot <= size, 'write past end of object', host, next_slot, size)
        if next_slot == size:
            ref(map_id)
            emit('post', host, space)
            stack.pop()


def verify(snap, inc, mutate):
    data = context(snap)
    plan = parse(inc)
    expected, counts = original(data)
    stats, locations = replay(data, plan, expected)
    report = dict(snapshot_sha256=sha256(snap).hexdigest(),
                  plan_sha256=sha256(inc.read_bytes()).hexdigest(),
                  depth=plan['Depth'], words=len(plan['Plan']), events=len(expected),
                  counts=Counter(e[0] for e in expected), stats=stats, **counts)
    if mutate:
        stale, _ = original(data, corrupt_hot=True)
        try:
            replay(data, plan, stale)
        except ValueError as exc:
            require(str(exc).startswith('tape word '), 'unexpected hot-ring failure', exc)
        else:
            raise ValueError('stale hot-ring reference escaped comparison')
        failures = ['stale_hot_ring']
        for k, pos in locations.items():
            altered = plan.copy()
            altered['Plan'] = plan['Plan'].copy()
            altered['Plan'][pos] ^= 4096 if k == 'weak_forward' else 1
            try:
                replay(data, altered, expected)
            except (IndexError, KeyError, ValueError):
                failures.append(k)
            else:
                raise AssertionError('mutation missed: ' + k)
        report['detected'] = sorted(failures)
    return report
