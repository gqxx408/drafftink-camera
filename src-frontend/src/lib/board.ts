/**
 * BoardStore（M1.5 融合主干，前端中心扩展路线）。
 *
 * 职责：
 *  - 持有融合元素数组 `pictures`；
 *  - 按 tag 路由到网格槽位（相机 → 2×2 四宫格；其它 → 3 列通用网格）；
 *  - 维护撤销栈，`addCapture` 支持「连拍合并为一步撤销」（coalesceMs 内连续拍照）。
 *
 * 沿用项目既有约定：不作为 Pinia store，由 App.vue 实例化一次后 props 下传。
 */
import { ref, type Ref } from 'vue'
import type { Picture, PictureTag } from './picture'
import type { VideoCaptureInfo } from './ipc'

let seq = 0
function nextId(): string {
  return `pic-${Date.now().toString(36)}-${(seq++).toString(36)}`
}

export interface BoardStore {
  pictures: Ref<Picture[]>
  /** 相机 2×2 网格的当前轮转槽位（0..3） */
  cameraSlot: Ref<number>
  /** 通用网格已用单元数 */
  genericCount: Ref<number>
  /** 通用网格列数 */
  genericCols: number
  /** 是否有可撤销的元素（响应式，驱动工具栏撤销按钮的禁用态） */
  canUndo: Ref<boolean>
  /**
   * 最近一次加入元素的时刻（ms 时间戳，0 = 从未）。
   * 与白板笔画的 lastAt 比较，决定「撤销最近一步」该撤图片还是撤笔画。
   */
  lastCaptureAt: Ref<number>
  /**
   * 把一次拍照加入白板：按 tag 路由到网格槽位。
   * coalesceMs 内的连续拍照（连拍）合并为同一步撤销（连拍一步撤）。
   */
  addCapture(info: VideoCaptureInfo, tag: PictureTag, coalesceMs?: number): Picture
  /** 撤销最近一步；返回是否撤掉了元素 */
  undo(): boolean
  /** 清空所有元素与撤销栈 */
  clearAll(): void
}

export function useBoard(): BoardStore {
  const pictures = ref<Picture[]>([]) as Ref<Picture[]>
  const cameraSlot = ref(0)
  const genericCount = ref(0)
  const genericCols = 3
  // 撤销栈：每项是一次撤销步骤包含的 picture id（连拍合并为一项）
  const undoStack: string[][] = []
  let lastPushAt = 0
  // 撤销栈是非响应式数组，用 ref 镜像深度供模板/计算属性读取
  const undoDepth = ref(0)
  const canUndo = ref(false)
  // 最近一次加入图片的时刻（与白板笔画时间戳比较，决定撤销优先级）
  const lastCaptureAt = ref(0)

  function routeSlot(tag: PictureTag): { row: number; col: number } {
    if (tag === 'camera') {
      const slot = cameraSlot.value
      cameraSlot.value = (slot + 1) % 4 // 2×2 轮转
      return { row: Math.floor(slot / 2), col: slot % 2 }
    }
    const idx = genericCount.value
    genericCount.value = idx + 1
    return { row: Math.floor(idx / genericCols), col: idx % genericCols }
  }

  function addCapture(
    info: VideoCaptureInfo,
    tag: PictureTag,
    coalesceMs = 600,
  ): Picture {
    const { row, col } = routeSlot(tag)
    const pic: Picture = {
      id: nextId(),
      tag,
      path: info.path,
      width: info.width,
      height: info.height,
      seq: info.seq,
      jpeg: Uint8Array.from(info.jpeg ?? []),
      row,
      col,
    }
    // 重新赋值以改变引用，触发下游 computed / watch 重绘（避免 Vue 对原地 push 不响应）
    pictures.value = [...pictures.value, pic]

    // 连拍合并：距上一步 < coalesceMs 则并入同一步撤销
    const now = Date.now()
    const last = undoStack[undoStack.length - 1]
    if (last && now - lastPushAt < coalesceMs) {
      last.push(pic.id)
    } else {
      undoStack.push([pic.id])
      lastPushAt = now
    }
    undoDepth.value = undoStack.length
    canUndo.value = undoDepth.value > 0
    lastCaptureAt.value = now
    return pic
  }

  function undo(): boolean {
    const step = undoStack.pop()
    undoDepth.value = undoStack.length
    canUndo.value = undoDepth.value > 0
    if (!step || step.length === 0) return false
    const remove = new Set(step)
    pictures.value = pictures.value.filter((p) => !remove.has(p.id))
    return true
  }

  function clearAll(): void {
    pictures.value = []
    undoStack.length = 0
    undoDepth.value = 0
    canUndo.value = false
    lastCaptureAt.value = 0
    cameraSlot.value = 0
    genericCount.value = 0
  }

  return {
    pictures,
    cameraSlot,
    genericCount,
    genericCols,
    canUndo,
    lastCaptureAt,
    addCapture,
    undo,
    clearAll,
  }
}

export type BoardStoreType = ReturnType<typeof useBoard>
