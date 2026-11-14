<script setup lang="ts">
/**
 * 主白板画布（M1.5 融合主干，前端中心扩展路线）：
 * 把 BoardStore.pictures 按 tag 路由渲染——
 *   相机（camera）→ 居中 2×2 四宫格；
 *   其它（generic）→ 底部 3 列通用网格（向上增长）。
 * 原生 Canvas 2D，复用图片 JPEG 字节（免读盘）。pointer-events:none，
 * 不抢占 stage 平移与批注层指针（批注层在其上方 z-index:15）。
 */
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { Picture } from '../lib/picture'

const props = defineProps({
  pictures: { type: Array as () => Picture[], required: true },
})

const canvas = ref<HTMLCanvasElement | null>(null)
let ctx: CanvasRenderingContext2D | null = null

// id → 已加载图片 + 对象 URL（撤销时释放，避免内存泄漏）
const loaded = new Map<string, { img: HTMLImageElement; url: string }>()

function ensureImage(pic: Picture): HTMLImageElement | null {
  const hit = loaded.get(pic.id)
  if (hit) return hit.img
  if (!pic.jpeg || pic.jpeg.length === 0) return null
  const blob = new Blob([pic.jpeg], { type: 'image/jpeg' })
  const url = URL.createObjectURL(blob)
  const img = new Image()
  img.onload = () => draw()
  img.onerror = () => {}
  img.src = url
  loaded.set(pic.id, { img, url })
  return img
}

function dropImage(id: string): void {
  const hit = loaded.get(id)
  if (hit) {
    URL.revokeObjectURL(hit.url)
    loaded.delete(id)
  }
}

function resize(): void {
  const el = canvas.value
  if (!el) return
  const parent = el.parentElement
  const w = parent?.clientWidth ?? window.innerWidth
  const h = parent?.clientHeight ?? window.innerHeight
  const dpr = window.devicePixelRatio || 1
  el.width = Math.max(1, Math.floor(w * dpr))
  el.height = Math.max(1, Math.floor(h * dpr))
  el.style.width = `${w}px`
  el.style.height = `${h}px`
  ctx = el.getContext('2d')
  if (ctx) ctx.setTransform(dpr, 0, 0, dpr, 0, 0)
  draw()
}

function drawCell(
  img: HTMLImageElement | null,
  x: number,
  y: number,
  cell: number,
  pic: Picture,
): void {
  if (!ctx) return
  const pad = Math.max(2, cell * 0.02)
  const ix = x + pad
  const iy = y + pad
  const iw = cell - pad * 2
  const ih = cell - pad * 2
  // 白底卡片 + 细边框
  ctx.fillStyle = '#ffffff'
  ctx.fillRect(x, y, cell, cell)
  ctx.strokeStyle = 'rgba(0,0,0,0.18)'
  ctx.lineWidth = 1
  ctx.strokeRect(x + 0.5, y + 0.5, cell - 1, cell - 1)
  if (img && img.complete && img.naturalWidth > 0) {
    // contain 适配，居中
    const r = Math.min(iw / img.naturalWidth, ih / img.naturalHeight)
    const dw = img.naturalWidth * r
    const dh = img.naturalHeight * r
    ctx.drawImage(img, ix + (iw - dw) / 2, iy + (ih - dh) / 2, dw, dh)
  }
  void pic
}

function draw(): void {
  if (!ctx || !canvas.value) return
  const w = canvas.value.clientWidth
  const h = canvas.value.clientHeight
  ctx.clearRect(0, 0, w, h)
  if (props.pictures.length === 0) return

  const camera = props.pictures.filter((p) => p.tag === 'camera')
  const generic = props.pictures.filter((p) => p.tag === 'generic')

  // 相机：居中 2×2 四宫格
  if (camera.length > 0) {
    const block = Math.min(w, h) * 0.9
    const cell = block / 2
    const ox = (w - block) / 2
    const oy = (h - block) / 2
    for (const pic of camera) {
      const img = ensureImage(pic)
      drawCell(img, ox + pic.col * cell, oy + pic.row * cell, cell, pic)
    }
  }

  // 通用：底部 3 列网格（向上增长）
  if (generic.length > 0) {
    const cols = 3
    const cell = w / cols
    const rows = Math.ceil(generic.length / cols)
    const stripH = rows * cell
    const oy = h - stripH
    for (const pic of generic) {
      const img = ensureImage(pic)
      drawCell(img, pic.col * cell, oy + pic.row * cell, cell, pic)
    }
  }
}

function onResize(): void {
  resize()
}

watch(
  () => props.pictures,
  (cur) => {
    const ids = new Set(cur.map((p) => p.id))
    for (const id of [...loaded.keys()]) if (!ids.has(id)) dropImage(id)
    resize() // 触发重绘
  },
)

onMounted(() => {
  resize()
  window.addEventListener('resize', onResize)
})

onBeforeUnmount(() => {
  window.removeEventListener('resize', onResize)
  for (const id of [...loaded.keys()]) dropImage(id)
})

/** 导出图片层 PNG（课堂留痕的无批注底图；backing 尺寸 = CSS×dpr） */
function exportBasePng(): Promise<Uint8Array> {
  const el = canvas.value
  if (!el) return Promise.resolve(new Uint8Array())
  return new Promise((resolve, reject) => {
    el.toBlob(
      async (blob) => {
        if (!blob) {
          reject(new Error('图片层 PNG 导出失败'))
          return
        }
        resolve(new Uint8Array(await blob.arrayBuffer()))
      },
      'image/png',
    )
  })
}

defineExpose({ exportBasePng })
</script>

<template>
  <canvas ref="canvas" class="board-canvas" />
</template>

<style scoped>
.board-canvas {
  position: absolute;
  inset: 0;
  z-index: 8; /* 低于批注层(15)，高于视频画布(5) */
  pointer-events: none; /* 不抢占 stage 平移 / 批注指针 */
}
</style>
