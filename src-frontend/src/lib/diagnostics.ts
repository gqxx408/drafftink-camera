/**
 * diagnostics.ts —— 把浏览器侧信息转发进 Rust 日志。
 *
 * 背景（"一开就卡死"排查）：Tauri 的 IPC 响应是 Rust → JS 的 eval 回调。
 * 一旦 JS 线程被同步逻辑占死，响应就永远送不回来，前端的 `await` 永不 resolve，
 * 而 **Rust 侧日志一切正常**——只看后端日志会完全看不出问题。
 *
 * 因此把 console.*、未捕获异常、未处理 Promise 拒绝全部转发到 Rust 日志（`[fe]` 前缀），
 * 与后端日志同文件、按时间排序，能直接看出卡在哪一步、是否抛了异常。
 */
import { invoke } from '@tauri-apps/api/core'

type Level = 'log' | 'info' | 'warn' | 'error'

function stringify(args: unknown[]): string {
  return args
    .map((a) => {
      if (typeof a === 'string') return a
      if (a instanceof Error) return `${a.name}: ${a.message}`
      try {
        return JSON.stringify(a)
      } catch {
        return String(a)
      }
    })
    .join(' ')
}

/** 安装前端诊断转发（应在 Vue mount 之前调用）。 */
export function installDiagnostics(): void {
  const send = (level: Level, args: unknown[]) => {
    const text = stringify(args)
    // invoke 本身失败也不能再抛，否则会造成日志风暴
    void invoke('app_trace', { step: `${level} ${text}` }).catch(() => {})
  }

  for (const level of ['log', 'info', 'warn', 'error'] as Level[]) {
    const original = console[level].bind(console)
    console[level] = (...args: unknown[]) => {
      original(...args)
      send(level, args)
    }
  }

  window.addEventListener('error', (e) => {
    send('error', [`未捕获异常: ${e.message} @ ${e.filename}:${e.lineno}:${e.colno}`])
  })

  window.addEventListener('unhandledrejection', (e) => {
    const reason = (e as PromiseRejectionEvent).reason
    send('error', [`未处理 Promise 拒绝: ${stringify([reason])}`])
  })
}
