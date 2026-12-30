"""Generate literal accessors for the pinned common DOM event names."""
from hashlib import sha256
import re


def install(project):
    path = project / "crates/obscura-js/js/bootstrap.js"
    js = path.read_text()
    if sha256(js.encode()).hexdigest() != "314908666a926dabb7cab2892bd397e4e49c7b8457552f4f629d6ba6dd824372":
        raise ValueError("Unexpected event handler template")
    names = js.split("const _globalEventHandlerNames = [", 1)[1].split("];", 1)[0]
    handlers = re.findall(r'"([a-z]+)"', names)
    header = "      const descriptor = Object.getOwnPropertyDescriptor({\n"
    body = js.split(header, 1)[1].split("      }, _on);", 1)[0]

    # Capture only the receiver kind for the common names. The special
    # names still use the computed descriptor in the original loop.
    def pair(event):
        key = 'on' + event
        literal = body.replace('get [_on]()', 'get ' + key + '()').replace('set [_on](', 'set ' + key + '(').replace('_on', repr(key))
        return ''.join(line[4:] + '\n' for line in literal.splitlines())

    def one(text, original, replacement):
        if text.count(original) != 1:
            raise ValueError("Ambiguous event handler substitution")
        return text.replace(original, replacement)

    start = js.index('const _globalEventHandlerNames = [')
    end = js.index('function _windowReflectingBodyElement()', start)
    old = js[start:end]
    helper = '''// The common accessors are ordinary distinct JS functions per interface.
// Only the receiver kind needs a closure. Using literal keys avoids one
// captured on-name per descriptor in the restored context. Keep the
// specialized members below on the original path.
function _commonEventHandlers(_kind) {
  return {
'''+''.join(map(pair, handlers))+'''  };
}

'''
    # Avoid per-name checks against mutable globals. The first three original
    # name arrays begin with the common prefix, the media arrays do not.
    before_loop = old.index('for (const [_proto, _kind, _names]')
    new = old[:before_loop] + helper + old[before_loop:]
    new = one(new, '  for (const _ev of _names) {','''  const common = _names.length >= _globalEventHandlerNames.length
    ? _commonEventHandlers(_kind) : null;
  for (const _ev of _names) {''')
    new = one(new, '      const descriptor = Object.getOwnPropertyDescriptor({','''      const descriptor = (common && Object.getOwnPropertyDescriptor(common, _on))
        || Object.getOwnPropertyDescriptor({''')
    new = one(new, body+'      }, _on);',''.join('  '+line+'\n' for line in body.splitlines())+'        }, _on);')
    result = js[:start] + new + js[end:]
    if sha256(result.encode()).hexdigest() != "585a2a4c3975fcefebef8d570ac58468bc279f439bcbea1ae2f32732148c8ed9":
        raise ValueError("Unexpected generated event handlers")
    path.write_text(result)
