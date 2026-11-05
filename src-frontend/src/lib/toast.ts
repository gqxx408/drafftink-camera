/**
 * 极简 toast：模块级 reactive 队列，任何组件直接 pushToast。
 */
import { reactive } from 'vue'

export interface Toast {
  id: number
  text: string
  kind: 'info' | 'error' | 'ok'
}

const state = reactive<{ items: Toast[] }>({ items: [] })
let nextId = 1

export function pushToast(text: string, kind: Toast['kind'] = 'info') {
  const id = nextId++
  state.items.push({ id, text, kind })
  setTimeout(() => {
    const i = state.items.findIndex((t) => t.id === id)
    if (i >= 0) state.items.splice(i, 1)
  }, 2600)
}

export function useToasts() {
  return state
}
