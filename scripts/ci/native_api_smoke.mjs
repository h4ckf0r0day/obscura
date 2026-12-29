// Run on the same OS as the packaged binaries. The fixtures never leave data URLs.
// node scripts/ci/native_api_smoke.mjs dist/default/obscura [dist/stealth/obscura]
import { execFileSync } from 'node:child_process'
import { resolve } from 'node:path'

function exercise() {
  const checks = {}
  function check(name, fn) {
    try {
      checks[name] = fn() === true
    } catch (e) {
      checks[name] = e.name
    }
  }
  check('geometry', () => {
    const rect = DOMRect.fromRect({x: 7, y: 5, width: -4, height: -2})
    return rect.left === 3 && rect.top === 3 && rect.right === 7 && rect.bottom === 5
  })
  check('liveChildren', () => {
    const el = document.createElement('section')
    el.innerHTML = '<i></i><b></b>'
    const list = el.children
    const second = list[1]
    second.remove()
    return list === el.children && list[1] === undefined && list.length === 1
  })
  check('tableReplacement', () => {
    const body = document.createElement('tbody')
    const row = body.appendChild(document.createElement('tr'))
    row.outerHTML = '<tr><td>A</td></tr><tr><td>B</td></tr>'
    return body.children.length === 2 && body.lastChild.firstChild.textContent === 'B'
  })
  check('grid', () => {
    const el = document.body.appendChild(document.createElement('div'))
    el.style.cssText = 'display:grid;width:80px;grid-template-columns:20px 1fr'
    return getComputedStyle(el).gridTemplateColumns === '20px 60px'
  })
  check('imageData', () => {
    const ctx = document.createElement('canvas').getContext('2d')
    const data = ctx.createImageData(2, 1)
    data.data.set([5, 10, 15, 255, 20, 25, 30, 255])
    ctx.putImageData(data, -1, 0)
    return ctx.getImageData(0, 0, 1, 1).data.join() === '20,25,30,255'
  })
  check('offlineBuffer', () => {
    const context = new OfflineAudioContext(1, 128, 44100)
    const buffer = context.createBuffer(1, 128, 44100)
    buffer.copyToChannel(new Float32Array([0.25, -0.5]), 0, 1)
    const output = new Float32Array(3)
    buffer.copyFromChannel(output, 0)
    return output.join() === '0,0.25,-0.5'
  })
  return checks
}

const binaries = process.argv.slice(2)
if (binaries.length < 1 || binaries.length > 2) {
  throw new Error('Expected a render binary and optionally a render+stealth binary')
}
const script = '(' + exercise.toString() + ')()'
const names = ['geometry', 'liveChildren', 'tableReplacement', 'grid', 'imageData', 'offlineBuffer']
for (const [index, binary] of binaries.entries()) {
  const mode = index ? 'stealth' : 'default'
  const flags = index ? ['--stealth', '--platform', 'host'] : []
  try {
    const raw = execFileSync(resolve(binary), [
      ...flags, 'fetch', 'data:text/html,<!doctype html><body></body>', '--quiet', '--eval', script,
    ], { encoding: 'utf8', timeout: 30000 })
    const checks = JSON.parse(raw)
    console.log(JSON.stringify({ host: process.platform, arch: process.arch, mode, checks }))
    if (!names.every(name => checks?.[name] === true)) process.exitCode = 1
  } catch (e) {
    console.error(mode, e.message)
    process.exitCode = 1
  }
}
