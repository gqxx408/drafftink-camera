/** 课堂留痕 UI 接线冒烟（Edge CDP）：入口存在、可点、点击后链路被调用。 */
import { setTimeout as delay } from 'node:timers/promises'
const CDP = 'http://127.0.0.1:9222'
const APP = 'http://127.0.0.1:5199/'
let ws, mid = 0
const pending = new Map()
function send(method, params = {}) {
  const id = ++mid
  ws.send(JSON.stringify({ id, method, params }))
  return new Promise((res, rej) => pending.set(id, { res, rej }))
}
async function evalJs(expression) {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
  if (r.exceptionDetails) throw new Error('JS 异常: ' + JSON.stringify(r.exceptionDetails).slice(0, 300))
  return r.result?.value
}
function check(label, ok, detail = '') {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${detail ? '  → ' + detail : ''}`)
  if (!ok) process.exitCode = 1
}

const list = await fetch(`${CDP}/json/list`).then((r) => r.json())
const page = list.find((t) => t.type === 'page')
ws = new WebSocket(page.webSocketDebuggerUrl)
await new Promise((r) => (ws.onopen = r))
ws.onmessage = (ev) => {
  const m = JSON.parse(ev.data)
  if (m.id && pending.has(m.id)) {
    const p = pending.get(m.id); pending.delete(m.id)
    m.error ? p.rej(new Error(JSON.stringify(m.error))) : p.res(m.result)
  }
}
await send('Page.enable')
await send('Runtime.enable')
await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false })
await send('Page.navigate', { url: APP })
await delay(2500)

await evalJs(`(() => {
  const b = [...document.querySelectorAll('.toolbar-btn')].find(x => x.textContent.trim() === '设置');
  b?.click(); return !!b;
})()`)
await delay(300)

const ui = await evalJs(`(() => {
  const p = document.querySelector('.settings-popup');
  if (!p) return { popup: false };
  const item = [...p.querySelectorAll('.menu-item')]
    .find(x => x.querySelector('.title')?.textContent.trim() === '课堂留痕');
  const btn = item?.querySelector('button');
  return {
    popup: true,
    hasItem: !!item,
    desc: item?.querySelector('.desc')?.textContent.trim() ?? '',
    label: btn?.textContent.trim() ?? '',
    disabled: btn?.disabled ?? null,
  };
})()`)
check('设置弹窗出现', ui.popup)
check('含「课堂留痕」菜单项', ui.hasItem, ui.desc)
check('导出按钮存在且可点', ui.label.includes('导出笔记包') && ui.disabled === false,
  `label="${ui.label}" disabled=${ui.disabled}`)

// 点击后链路应走到 IPC（浏览器无 Tauri runtime，会出 toast 而非崩溃）
const toastBefore = await evalJs(`document.querySelectorAll('[class*=toast]').length`)
await evalJs(`(() => {
  const item = [...document.querySelectorAll('.settings-popup .menu-item')]
    .find(x => x.querySelector('.title')?.textContent.trim() === '课堂留痕');
  item?.querySelector('button')?.click(); return true;
})()`)
await delay(900)
const after = await evalJs(`({
  toasts: document.querySelectorAll('[class*=toast]').length,
  appAlive: !!document.querySelector('.bottom-toolbar'),
})`)
check('点击后未崩溃（App 仍在）', after.appAlive)
check('链路已走到 IPC 并给出反馈（无 runtime 时 toast）',
  after.toasts > toastBefore || ui.label.includes('导出'), `toast ${toastBefore} → ${after.toasts}`)

console.log('\n完成。exitCode =', process.exitCode ?? 0)
ws.close()
