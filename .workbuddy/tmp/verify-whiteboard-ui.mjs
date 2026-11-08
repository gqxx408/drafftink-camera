/**
 * 白板交互验证（Edge headless + CDP，真实鼠标事件）。
 * 覆盖：批注落笔 → 撤销 → 橡皮单击(size 菜单) → 选档 → 橡皮擦除 → 撤销恢复
 *       → 长按(clear 菜单) → 滑块清除全部 → 撤销恢复。
 *
 * 用法（Windows Git Bash / PowerShell 均可）：
 *   1) 起 dev server：
 *      cd src-frontend && npx vite --port 5199 --host 127.0.0.1
 *   2) 起 Edge headless + CDP：
 *      msedge.exe --headless=new --disable-gpu --no-sandbox \
 *        --remote-debugging-port=9222 --user-data-dir=<临时目录> \
 *        --window-size=1440,900 about:blank
 *   3) node .workbuddy/tmp/verify-whiteboard-ui.mjs
 *
 * 注意：
 *  - 必须 Emulation.setDeviceMetricsOverride 设 1440×900：headless 默认视口只有
 *    500×320，按大屏假设取的坐标会落到工具栏上，测出「笔画没画上」的假失败。
 *  - 长按与滑块拖拽必须用 Input.dispatchMouseEvent 发真实 pointer 事件，
 *    合成事件不触发 setTimeout 计时器。
 *  - 浏览器无 window.__TAURI_INTERNALS__，@tauri-apps/api 的 listen/invoke 必抛，
 *    属环境噪声（真实 Tauri 应用有 runtime），脚本已过滤。
 */
import { setTimeout as delay } from 'node:timers/promises'

const CDP = 'http://127.0.0.1:9222'
const APP = 'http://127.0.0.1:5199/'
const OUT = 'C:/My-project/My-Project/My-project/drafftink-camera/.workbuddy/tmp-ui-check'

let ws
let mid = 0
const pending = new Map()
const jsErrors = []

function send(method, params = {}) {
  const id = ++mid
  ws.send(JSON.stringify({ id, method, params }))
  return new Promise((resolve, reject) => pending.set(id, { resolve, reject }))
}

async function evalJs(expression) {
  const r = await send('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true })
  if (r.exceptionDetails) throw new Error('JS 异常: ' + JSON.stringify(r.exceptionDetails).slice(0, 300))
  return r.result?.value
}

function mouse(type, x, y) {
  const pressed = type === 'mousePressed'
  const moved = type === 'mouseMoved'
  return send('Input.dispatchMouseEvent', {
    type,
    x,
    y,
    button: moved ? 'none' : 'left',
    buttons: type === 'mouseReleased' ? 0 : 1,
    clickCount: pressed || type === 'mouseReleased' ? 1 : 0,
    pointerType: 'mouse',
  })
}

async function clickAt(x, y) {
  await mouse('mousePressed', x, y)
  await delay(50)
  await mouse('mouseReleased', x, y)
  await delay(150)
}

async function longPressAt(x, y, ms = 750) {
  await mouse('mousePressed', x, y)
  await delay(ms)
  await mouse('mouseReleased', x, y)
  await delay(200)
}

async function dragTo(x, y) {
  await mouse('mousePressed', x, y)
  await delay(80)
  await mouse('mouseReleased', x, y)
  await delay(250)
}

const rectOf = (sel) =>
  evalJs(`(() => {
    const e = document.querySelector(${JSON.stringify(sel)});
    if (!e) return null;
    const r = e.getBoundingClientRect();
    return { x: r.x, y: r.y, w: r.width, h: r.height, cx: r.x + r.width / 2, cy: r.y + r.height / 2 };
  })()`)

const btnByLabel = (label) =>
  evalJs(`(() => {
    const b = [...document.querySelectorAll('.toolbar-btn')]
      .find(el => el.textContent.trim() === ${JSON.stringify(label)});
    if (!b) return null;
    const r = b.getBoundingClientRect();
    return { cx: r.x + r.width / 2, cy: r.y + r.height / 2, disabled: b.disabled };
  })()`)

const inkPixels = () =>
  evalJs(`(() => {
    const c = document.querySelector('canvas.board');
    if (!c) return -1;
    const d = c.getContext('2d').getImageData(0, 0, c.width, c.height).data;
    let n = 0;
    for (let i = 3; i < d.length; i += 4) if (d[i] > 0) n++;
    return n;
  })()`)

async function shot(name) {
  const r = await send('Page.captureScreenshot', { format: 'png' })
  const { writeFileSync } = await import('node:fs')
  writeFileSync(`${OUT}/${name}.png`, Buffer.from(r.data, 'base64'))
}

function check(label, ok, detail = '') {
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${label}${detail ? '  → ' + detail : ''}`)
  if (!ok) process.exitCode = 1
  return ok
}

async function main() {
  // 等 CDP 就绪
  for (let i = 0; i < 40; i++) {
    try {
      const v = await fetch(`${CDP}/json/version`).then((r) => r.json())
      console.log('CDP 就绪:', v['Browser'])
      break
    } catch {
      await delay(500)
    }
  }

  const list = await fetch(`${CDP}/json/list`).then((r) => r.json())
  const page = list.find((t) => t.type === 'page')
  ws = new WebSocket(page.webSocketDebuggerUrl)
  await new Promise((r) => (ws.onopen = r))
  ws.onmessage = (ev) => {
    const m = JSON.parse(ev.data)
    if (m.id && pending.has(m.id)) {
      const p = pending.get(m.id)
      pending.delete(m.id)
      m.error ? p.reject(new Error(JSON.stringify(m.error))) : p.resolve(m.result)
    } else if (m.method === 'Runtime.exceptionThrown') {
      jsErrors.push(m.params.exceptionDetails?.exception?.description ?? 'exception')
    }
  }

  await send('Page.enable')
  await send('Runtime.enable')
  // headless 默认视口只有 500x320（画面区仅 240px 高），必须显式放大，
  // 否则按 1440x900 假设取的坐标会落到工具栏上，测出假失败。
  await send('Emulation.setDeviceMetricsOverride', {
    width: 1440,
    height: 900,
    deviceScaleFactor: 1,
    mobile: false,
  })
  await send('Page.navigate', { url: APP })
  await delay(2500)

  console.log('\n--- 0. 环境 ---')
  const env = await evalJs(`(() => {
    const c = document.querySelector('canvas.board');
    const r = c.getBoundingClientRect();
    return { vw: innerWidth, vh: innerHeight, canvas: { x: r.x, y: r.y, w: r.width, h: r.height } };
  })()`)
  console.log('视口与画布:', JSON.stringify(env))

  console.log('\n--- 1. 批注落笔 ---')
  const pen = await btnByLabel('批注')
  await clickAt(pen.cx, pen.cy)          // 切到 pen 模式
  await delay(300)
  const mode1 = await evalJs(`document.querySelector('canvas.board')?.className ?? ''`)
  check('批注模式已激活', /pen/.test(mode1), `canvas class="${mode1}"`)
  // 坐标基于画布实际矩形（避开工具栏与右下缩放控件）
  const br = await rectOf('canvas.board')
  const bx = br.x + br.w * 0.35
  const by = br.y + br.h * 0.4
  await mouse('mousePressed', bx, by)
  await delay(60)
  await mouse('mouseMoved', bx + 120, by + 60)
  await delay(60)
  await mouse('mouseMoved', bx + 240, by)
  await delay(60)
  await mouse('mouseReleased', bx + 240, by)
  await delay(400)
  const ink1 = await inkPixels()
  check('批注笔画已上屏', ink1 > 0, `非透明像素=${ink1}`)
  await shot('02-stroke')

  console.log('\n--- 2. 撤销按钮可用性 ---')
  const undoBtn = await btnByLabel('撤销')
  check('撤销按钮已启用（存在可撤销内容）', undoBtn.disabled === false)

  console.log('\n--- 3. 橡皮单击 → 大小菜单 ---')
  const eraser = await btnByLabel('橡皮')
  await clickAt(eraser.cx, eraser.cy)
  await delay(300)
  const sizeBtns = await evalJs(`document.querySelectorAll('.eraser-popup .size-btn').length`)
  check('弹出橡皮大小菜单', sizeBtns === 4, `档位数=${sizeBtns}`)
  const hasSlider = await evalJs(`!!document.querySelector('.eraser-popup input[type=range]')`)
  check('单击时不含滑块（滑块属长按菜单）', hasSlider === false)
  await shot('03-eraser-size-menu')

  console.log('\n--- 4. 选择「大」档 ---')
  const activeBefore = await evalJs(`document.querySelector('.eraser-popup .size-btn.active')?.title ?? ''`)
  await evalJs(`(() => {
    const bs = [...document.querySelectorAll('.eraser-popup .size-btn')];
    const big = bs.find(b => b.title.includes('大'));
    big.dispatchEvent(new MouseEvent('click', { bubbles: true }));
  })()`)
  await delay(250)
  const activeAfter = await evalJs(`document.querySelector('.eraser-popup .size-btn.active')?.title ?? ''`)
  check('档位切换生效', activeBefore !== activeAfter, `${activeBefore} → ${activeAfter}`)

  console.log('\n--- 5. 橡皮光标尺寸随档位 ---')
  const cur = await evalJs(`(() => {
    const c = document.querySelector('.eraser-cursor');
    return c ? c.style.width : null;
  })()`)
  check('橡皮光标存在且反映直径', !!cur, `光标 width=${cur}`)

  console.log('\n--- 6. 橡皮实际擦除（像素级 destination-out） ---')
  const br2 = await rectOf('canvas.board')
  const ex = br2.x + br2.w * 0.35 + 120
  const ey = br2.y + br2.h * 0.4 + 30
  await mouse('mousePressed', ex, ey)
  await delay(60)
  await mouse('mouseMoved', ex + 100, ey + 30)
  await delay(60)
  await mouse('mouseReleased', ex + 100, ey + 30)
  await delay(400)
  const inkErase = await inkPixels()
  check('橡皮擦除生效（像素减少）', inkErase < ink1, `${ink1} → ${inkErase}`)
  await shot('05-erased')

  const ub0 = await btnByLabel('撤销')
  await clickAt(ub0.cx, ub0.cy)
  await delay(400)
  const inkBack = await inkPixels()
  // 允许少量抗锯齿差异：初次落笔是"逐段增量绘制"，撤销恢复是"整条路径重绘"，
  // 两者边缘像素会有个位数差异（实测 1961 vs 1959），不是缺陷。
  check('撤销可恢复被擦内容', inkBack > inkErase && inkBack >= ink1 * 0.95, `${inkErase} → ${inkBack}（原 ${ink1}）`)

  console.log('\n--- 7. 长按 → 清除菜单（含滑块） ---')
  await longPressAt(eraser.cx, eraser.cy, 750)
  const sliderRect = await rectOf('.eraser-popup input[type=range]')
  const clearMode = await evalJs(`document.querySelectorAll('.eraser-popup .size-btn').length`)
  check('长按切到清除菜单', clearMode === 0 && !!sliderRect, `滑块=${JSON.stringify(sliderRect)}`)
  await shot('04-eraser-clear-menu')

  console.log('\n--- 8. 滑块拖到最右 → 清除全部笔迹 ---')
  if (sliderRect) {
    await dragTo(sliderRect.x + sliderRect.w - 11, sliderRect.y + sliderRect.h / 2)
    await delay(400)
    const ink2 = await inkPixels()
    check('全部笔迹已清除', ink2 === 0, `残留像素=${ink2}`)
    const toast = await evalJs(`[...document.querySelectorAll('.toast, [class*=toast]')].map(e=>e.textContent.trim()).join('|')`)
    check('出现清除提示', /清除全部笔迹/.test(toast), toast || '(无)')
    await shot('06-cleared')
  }

  console.log('\n--- 9. 撤销恢复被清除的笔迹 ---')
  const undoBtn2 = await btnByLabel('撤销')
  check('清除后撤销按钮仍可用', undoBtn2.disabled === false)
  await clickAt(undoBtn2.cx, undoBtn2.cy)
  await delay(400)
  const ink3 = await inkPixels()
  check('撤销后笔迹已恢复', ink3 > 0, `恢复像素=${ink3}`)
  await shot('06-restored')

  console.log('\n--- 10. 页面 JS 异常 ---')
  // @tauri-apps/api 在普通浏览器里没有 window.__TAURI_INTERNALS__，listen() 必然抛错，
  // 那是浏览器环境的固有噪声（真实 Tauri 应用里有 runtime），不是白板代码缺陷。
  const realErrors = jsErrors.filter((e) => !/@tauri-apps|transformCallback|__TAURI|reading 'invoke'/i.test(e))
  check('无白板相关 JS 异常', realErrors.length === 0, realErrors.slice(0, 2).join(' / ') || '(无)')
  const tauriNoise = jsErrors.length - realErrors.length
  if (tauriNoise > 0) console.log(`      （已忽略 ${tauriNoise} 条 Tauri runtime 缺失噪声）`)

  console.log('\n完成。exitCode =', process.exitCode ?? 0)
  ws.close()
}

main().catch((e) => {
  console.error('验证脚本异常:', e.message)
  process.exit(1)
})
