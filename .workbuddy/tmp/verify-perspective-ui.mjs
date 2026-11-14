/**
 * 透视校正 UI 接线冒烟测试（Edge headless + CDP）。
 * 验证：设置开关可用 → 角点层挂载 4 个角点 → 拖拽事件导通 → 重置按钮出现且可点。
 * 前置：vite 5199 + Edge CDP 9222（与 verify-perspective.mjs 相同）。
 */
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
  if (r.exceptionDetails) throw new Error('JS 异常: ' + JSON.stringify(r.exceptionDetails).slice(0, 400))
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

// 打开设置弹窗
const opened = await evalJs(`(() => {
  const b = [...document.querySelectorAll('.toolbar-btn')].find(x => x.textContent.trim() === '设置');
  if (!b) return false;
  b.click();
  return true;
})()`)
check('设置按钮可点', opened)
await delay(300)

const before = await evalJs(`(() => {
  const p = document.querySelector('.settings-popup');
  if (!p) return { popup: false };
  const cbs = [...p.querySelectorAll('input[type=checkbox]')];
  const titles = [...p.querySelectorAll('.menu-item-label .title')].map(x => x.textContent.trim());
  return { popup: true, title: titles, switchCount: cbs.length, anyDisabled: cbs.some(c => c.disabled) };
})()`)
check('设置弹窗出现', before.popup)
check('含「透视校正」项', before.title?.includes('透视校正'), before.title?.join('/'))
check('透视校正开关已启用（非 disabled）', before.switchCount >= 1 && !before.anyDisabled,
  `开关数=${before.switchCount} disabled=${before.anyDisabled}`)

// 开启透视校正
const toggled = await evalJs(`(() => {
  const cb = document.querySelector('.settings-popup input[type=checkbox]');
  if (!cb) return false;
  cb.checked = true;
  cb.dispatchEvent(new Event('change', { bubbles: true }));
  return true;
})()`)
check('开关 change 事件已派发', toggled)
await delay(400)

const on = await evalJs(`(() => {
  const ov = document.querySelector('.perspective-overlay');
  const corners = document.querySelectorAll('.perspective-overlay .corner');
  const reset = [...document.querySelectorAll('.settings-popup .action-btn')]
    .some(b => b.textContent.includes('重置四角'));
  return {
    overlay: !!ov,
    cornerCount: corners.length,
    transforms: [...corners].map(c => c.getAttribute('transform')),
    pointerEvents: ov ? getComputedStyle(ov).pointerEvents : null,
    cornerPointerEvents: corners.length ? getComputedStyle(corners[0]).pointerEvents : null,
    reset,
  };
})()`)
check('角点层已挂载', on.overlay)
check('渲染出 4 个角点', on.cornerCount === 4, `实际 ${on.cornerCount}`)
check('角点层容器不吃指针（不挡批注）', on.pointerEvents === 'none', on.pointerEvents)
check('角点自身可接收指针', on.cornerPointerEvents === 'auto', on.cornerPointerEvents)
check('「重置四角」按钮出现', on.reset)

// 拖拽第一个角点：验证事件链路导通（transform 应变化）
const drag = await evalJs(`(() => {
  const c = document.querySelectorAll('.perspective-overlay .corner')[0];
  if (!c) return null;
  const r = c.getBoundingClientRect();
  return { x: r.x + r.width / 2, y: r.y + r.height / 2, before: c.getAttribute('transform') };
})()`)
if (drag) {
  const x = Math.max(2, drag.x), y = Math.max(2, drag.y)
  await send('Input.dispatchMouseEvent', { type: 'mousePressed', x, y, button: 'left', buttons: 1, clickCount: 1, pointerType: 'mouse' })
  await delay(60)
  await send('Input.dispatchMouseEvent', { type: 'mouseMoved', x: x + 120, y: y + 90, button: 'left', buttons: 1, clickCount: 0, pointerType: 'mouse' })
  await delay(60)
  await send('Input.dispatchMouseEvent', { type: 'mouseReleased', x: x + 120, y: y + 90, button: 'left', buttons: 0, clickCount: 1, pointerType: 'mouse' })
  await delay(300)
  const after = await evalJs(`document.querySelectorAll('.perspective-overlay .corner')[0]?.getAttribute('transform') ?? ''`)
  check('拖拽角点后坐标发生变化', after !== drag.before, `${drag.before} → ${after}`)
}

// 重置四角：拖角点会让设置菜单收起（App 的 pointerdown 捕获会关弹窗），
// 所以优先用画面内角点层的重置入口。
const resetOk = await evalJs(`(() => {
  const b = document.querySelector('.perspective-overlay .reset-btn')
    || [...document.querySelectorAll('.settings-popup .action-btn')]
         .find(x => x.textContent.includes('重置四角'));
  if (!b) return false;
  b.click();
  return true;
})()`)
check('重置入口可用（画面内或设置内）', resetOk)
await delay(300)
const afterReset = await evalJs(`[...document.querySelectorAll('.perspective-overlay .corner')].map(c => c.getAttribute('transform'))`)
check('重置后四角仍在（回到默认位置）', afterReset.length === 4, afterReset.join(' | '))

// 关闭开关后角点层卸载（菜单若已收起，先重新打开）
const needOpen = await evalJs(`!document.querySelector('.settings-popup')`)
if (needOpen) {
  await evalJs(`(() => {
    const b = [...document.querySelectorAll('.toolbar-btn')].find(x => x.textContent.trim() === '设置');
    b?.click();
    return !!b;
  })()`)
  await delay(300)
}
const checkboxFound = await evalJs(`(() => {
  const cb = document.querySelector('.settings-popup input[type=checkbox]');
  if (!cb) return false;
  cb.checked = false;
  cb.dispatchEvent(new Event('change', { bubbles: true }));
  return true;
})()`)
check('可关闭透视校正开关', checkboxFound)
await delay(300)
const off = await evalJs(`!!document.querySelector('.perspective-overlay')`)
check('关闭后角点层卸载', off === false)

console.log('\n完成。exitCode =', process.exitCode ?? 0)
ws.close()
