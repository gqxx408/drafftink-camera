/**
 * 融合元素模型（M1.5 融合主干，前端中心扩展路线）。
 *
 * 一次「拍照入白板」产生一张 Picture，由 BoardStore 按 tag 路由到网格槽位。
 * jpeg 直接来自 video_capture 返回的字节，前端免读盘渲染。
 */

/** 来源 tag：主相机 → 'camera'（四宫格 2×2）；其它来源 → 'generic'（通用网格） */
export type PictureTag = 'camera' | 'generic'

export interface Picture {
  id: string
  tag: PictureTag
  /** 落盘路径（保留，便于另存/导出） */
  path: string
  width: number
  height: number
  seq: number
  /** JPEG 字节（来自 video_capture 返回），前端直接渲染，免读盘 */
  jpeg: Uint8Array
  /** 网格布局：行/列（相机 2×2；通用按行优先网格） */
  row: number
  col: number
}
