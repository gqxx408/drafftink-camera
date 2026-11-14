/**
 * gl-background.ts（设计文档 v0.2 §6/§10/§5 D2/D4）
 *
 * WebGL 背景纹理层：展台预览帧铺底，批注层（既有 annotation 引擎）作为
 * 前景独立叠加。无帧时渲染深灰占位态（灰屏，§14 Gray）。
 *
 * 纹理更新策略（§10）：
 * - 首帧 texImage2D 建立纹理；同尺寸后续帧 texSubImage2D 原位更新；
 * - 分辨率变化（档位切换 / 设备切换）自动重建纹理；
 * - 1280×720 MJPEG ~1–3 MiB/s 的预算由解码后的位图上传承担。
 *
 * 画面处理（v0.4 新增）：
 * - **旋转**：在片元着色器里做像素级 uv 变换（不是 CSS 旋转），90°/270° 时
 *   canvas 宽高互换，与 Rust `capture::geometry::apply_for_capture`（先旋转后镜像）
 *   同序，保证「预览 = 落盘照片」。
 * - **降噪**：3×3 保边滤波（双边式：空间权重 × 值域权重），只压噪点不糊文字边缘。
 *   强度 0..1 与原图插值，0 即关闭。
 * - **透视校正**：片元着色器用 `u_homography`（H⁻¹，输出矩形→显示梯形）
 *   做透视除法采样，把用户拖出的文档四角梯形拉回矩形。校正区域外输出深灰。
 *   顺序在 geom() 之前：四角是用户在「看到的画面」上拖的，属显示空间。
 *
 * ⚠️ 精度：片元着色器必须用 highp。降噪要在 uv 上加 texel 偏移（1280 宽时约
 * 1/1280 ≈ 0.0008），而 mediump（16 位浮点）精度约 1/1024 —— 邻域偏移会被
 * 量化掉，9 次采样全落在同一像素，降噪会**静默失效**（画面看着没变）。
 * 故按规范用 GL_FRAGMENT_PRECISION_HIGH 条件提升。
 */

import { IDENTITY_MAT3_COL } from '../lib/homography'

const VERT_SRC = `
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
  // 位图原点在左上，纹理坐标翻 Y 使画面正立
  v_uv = vec2((a_pos.x + 1.0) * 0.5, 1.0 - (a_pos.y + 1.0) * 0.5);
  gl_Position = vec4(a_pos, 0.0, 1.0);
}
`;

const FRAG_SRC = `
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

varying vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_texel;      // 1/纹理尺寸（邻域采样步长）
uniform float u_denoise;   // 降噪强度 0..1（0 = 关闭）
uniform float u_rotate;    // 0/1/2/3 → 0°/90°/180°/270°（顺时针）
uniform float u_mirror;    // 0/1 水平镜像
uniform mat3 u_homography; // 透视校正：输出矩形 → 显示画面梯形（H 的逆）
uniform float u_perspectiveOn; // 0/1 是否启用透视校正

/**
 * 输出坐标 → 源纹理坐标的映射。
 * 与 Rust apply_for_capture 同序：最终画面 = mirror(rotate(src))，
 * 故先对输出坐标施加镜像 M，再走旋转的「输出→源」映射 R_out2src。
 * 推导（源 W×H，顺时针 90°：src(x,y) → dst(H-1-y, x)）：
 *   0°   : (u, v)
 *   90°  : (v, 1-u)
 *   180° : (1-u, 1-v)
 *   270° : (1-v, u)
 */
vec2 geom(vec2 uv) {
  vec2 q = uv;
  if (u_mirror > 0.5) q.x = 1.0 - q.x;      // M(p)
  if (u_rotate < 0.5)      q = vec2(q.x, q.y);
  else if (u_rotate < 1.5) q = vec2(q.y, 1.0 - q.x);
  else if (u_rotate < 2.5) q = vec2(1.0 - q.x, 1.0 - q.y);
  else                     q = vec2(1.0 - q.y, q.x);
  return q;
}

void main() {
  vec2 uv = v_uv;

  // 1) 透视校正：把输出矩形像素映射回「显示画面」的梯形内坐标。
  //    用户在看到的画面上拖四角，故这一步必须在 geom() 之前（显示空间），
  //    旋转/镜像随后作用于梯形内坐标，再落到纹理。
  if (u_perspectiveOn > 0.5) {
    vec3 p = u_homography * vec3(uv, 1.0);
    if (abs(p.z) < 1e-6) {
      gl_FragColor = vec4(0.04, 0.04, 0.045, 1.0);
      return;
    }
    uv = p.xy / p.z;                       // 透视除法
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
      gl_FragColor = vec4(0.04, 0.04, 0.045, 1.0); // 校正区域外：深灰
      return;
    }
  }

  // 2) 软件几何：旋转 / 镜像（输出→源纹理坐标）
  uv = geom(uv);

  vec3 c = texture2D(u_tex, uv).rgb;

  if (u_denoise > 0.001) {
    // 3×3 保边滤波：空间权重 × 值域权重。
    // 值域权重让颜色与中心差异大的邻域几乎不参与，文字/线条边缘得以保留。
    vec3 sum = vec3(0.0);
    float wsum = 0.0;
    for (int j = -1; j <= 1; j++) {
      for (int i = -1; i <= 1; i++) {
        vec3 s = texture2D(u_tex, uv + vec2(float(i), float(j)) * u_texel).rgb;
        float sw = (i == 0 && j == 0) ? 1.0 : ((i == 0 || j == 0) ? 0.75 : 0.5);
        float d = dot(abs(s - c), vec3(0.3333));
        float w = sw / (1.0 + d * d * 12.0);
        sum += s * w;
        wsum += w;
      }
    }
    c = mix(c, sum / wsum, u_denoise);
  }

  gl_FragColor = vec4(c, 1.0);
}
`;

/** 灰屏占位色（文档 D4：灰色占位态） */
const GRAY_COLOR = [0.09, 0.09, 0.095, 1.0];

export class GlBackground {
  private gl: WebGLRenderingContext;
  private program: WebGLProgram | null = null;
  private tex: WebGLTexture | null = null;
  private quad: WebGLBuffer | null = null;
  private texWidth = 0;
  private texHeight = 0;
  private disposed = false;

  /** 旋转档位 0..3（0°/90°/180°/270° 顺时针） */
  private rotateSteps = 0;
  /** 水平镜像 */
  private mirrorOn = false;
  /** 降噪强度 0..1 */
  private denoiseStrength = 0;

  private uTexel: WebGLUniformLocation | null = null;
  private uDenoise: WebGLUniformLocation | null = null;
  private uRotate: WebGLUniformLocation | null = null;
  private uMirror: WebGLUniformLocation | null = null;
  private uHomography: WebGLUniformLocation | null = null;
  private uPerspectiveOn: WebGLUniformLocation | null = null;

  constructor(private canvas: HTMLCanvasElement) {
    const gl = canvas.getContext("webgl", {
      alpha: false,
      antialias: false,
      powerPreference: "low-power",
    });
    if (!gl) throw new Error("WebGL 不可用（WebView2 109 应支持 WebGL1）");
    this.gl = gl;
    this.initGl();
    this.drawGray();
  }

  private initGl(): void {
    const gl = this.gl;

    const compile = (type: number, src: string): WebGLShader => {
      const shader = gl.createShader(type)!;
      gl.shaderSource(shader, src);
      gl.compileShader(shader);
      if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) {
        const info = gl.getShaderInfoLog(shader);
        gl.deleteShader(shader);
        throw new Error(`shader 编译失败: ${info}`);
      }
      return shader;
    };

    const program = gl.createProgram()!;
    gl.attachShader(program, compile(gl.VERTEX_SHADER, VERT_SRC));
    gl.attachShader(program, compile(gl.FRAGMENT_SHADER, FRAG_SRC));
    gl.linkProgram(program);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      const info = gl.getProgramInfoLog(program);
      throw new Error(`program 链接失败: ${info}`);
    }
    this.program = program;
    gl.useProgram(program);

    // 全屏两三角形
    const quad = gl.createBuffer()!;
    gl.bindBuffer(gl.ARRAY_BUFFER, quad);
    gl.bufferData(
      gl.ARRAY_BUFFER,
      new Float32Array([-1, -1, 1, -1, -1, 1, -1, 1, 1, -1, 1, 1]),
      gl.STATIC_DRAW,
    );
    const aPos = gl.getAttribLocation(program, "a_pos");
    gl.enableVertexAttribArray(aPos);
    gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 0, 0);
    this.quad = quad;

    const tex = gl.createTexture()!;
    gl.bindTexture(gl.TEXTURE_2D, tex);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    this.tex = tex;

    const uTex = gl.getUniformLocation(program, "u_tex");
    gl.uniform1i(uTex, 0);

    this.uTexel = gl.getUniformLocation(program, "u_texel");
    this.uDenoise = gl.getUniformLocation(program, "u_denoise");
    this.uRotate = gl.getUniformLocation(program, "u_rotate");
    this.uMirror = gl.getUniformLocation(program, "u_mirror");
    this.uHomography = gl.getUniformLocation(program, "u_homography");
    this.uPerspectiveOn = gl.getUniformLocation(program, "u_perspectiveOn");
    gl.uniform1f(this.uDenoise, 0);
    gl.uniform1f(this.uRotate, 0);
    gl.uniform1f(this.uMirror, 0);
    gl.uniformMatrix3fv(this.uHomography, false, IDENTITY_MAT3_COL);
    gl.uniform1f(this.uPerspectiveOn, 0);
  }

  /**
   * 设置画面几何（软件几何，事实来源是 Rust AppState.geometry）。
   * @param deg 0/90/180/270（顺时针）
   * @param mirror 是否水平镜像
   */
  setGeometry(deg: number, mirror: boolean): void {
    if (this.disposed) return;
    const steps = ((Math.round(deg / 90) % 4) + 4) % 4;
    const changed = steps !== this.rotateSteps || mirror !== this.mirrorOn;
    this.rotateSteps = steps;
    this.mirrorOn = mirror;
    if (!changed) return;
    this.gl.uniform1f(this.uRotate, steps);
    this.gl.uniform1f(this.uMirror, mirror ? 1 : 0);
    this.redrawTexture();
  }

  /** 设置降噪强度 0..1（0 = 关闭）。 */
  setDenoise(strength: number): void {
    if (this.disposed) return;
    const s = Math.min(1, Math.max(0, strength));
    if (Math.abs(s - this.denoiseStrength) < 1e-4) return;
    this.denoiseStrength = s;
    this.gl.uniform1f(this.uDenoise, s);
    this.redrawTexture();
  }

  /**
   * 设置透视校正矩阵（列主序 Float32Array(9)，由 rectifyMatrix 计算）。
   * 传 null 即关闭并恢复单位矩阵。
   */
  setHomography(columnMajor: Float32Array | null): void {
    if (this.disposed) return;
    this.gl.uniformMatrix3fv(this.uHomography, false, columnMajor ?? IDENTITY_MAT3_COL);
    this.gl.uniform1f(this.uPerspectiveOn, columnMajor ? 1 : 0);
    this.redrawTexture();
  }

  /** 上传新帧并绘制。位图由调用方（FrameReceiver 的消费者）负责释放。 */
  draw(bitmap: ImageBitmap | HTMLImageElement): void {
    if (this.disposed) return;
    const gl = this.gl;
    this.syncCanvasSize(bitmap.width, bitmap.height);

    gl.bindTexture(gl.TEXTURE_2D, this.tex);
    if (
      this.texWidth !== bitmap.width ||
      this.texHeight !== bitmap.height
    ) {
      // 分辨率变化（档位/设备切换）：重建存储
      this.texWidth = bitmap.width;
      this.texHeight = bitmap.height;
      gl.texImage2D(
        gl.TEXTURE_2D,
        0,
        gl.RGBA,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        bitmap,
      );
      // 邻域采样步长随纹理尺寸更新
      gl.uniform2f(this.uTexel, 1 / bitmap.width, 1 / bitmap.height);
    } else {
      // 同尺寸原位更新（§10 热路径）
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, gl.RGBA, gl.UNSIGNED_BYTE, bitmap);
    }

    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.drawArrays(gl.TRIANGLES, 0, 6);
  }

  /**
   * 只重画已上传的纹理（不重新上传位图）。
   * 旋转/降噪变更时用：纹理仍在显存里，无需再喂一帧即可立即生效。
   */
  private redrawTexture(): void {
    if (this.disposed || !this.tex) return;
    const gl = this.gl;
    if (this.texWidth === 0 || this.texHeight === 0) return;
    this.syncCanvasSize(this.texWidth, this.texHeight);
    gl.bindTexture(gl.TEXTURE_2D, this.tex);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.drawArrays(gl.TRIANGLES, 0, 6);
  }

  /** 灰屏占位（D4）。 */
  drawGray(): void {
    if (this.disposed) return;
    const gl = this.gl;
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(
      GRAY_COLOR[0],
      GRAY_COLOR[1],
      GRAY_COLOR[2],
      GRAY_COLOR[3],
    );
    gl.clear(gl.COLOR_BUFFER_BIT);
  }

  private syncCanvasSize(w: number, h: number): void {
    // canvas 跟随帧分辨率，CSS 负责拉伸铺满容器（保持由布局层控制）。
    // 旋转 90°/270° 时画面长宽互换，canvas 固有尺寸要跟着换，
    // 否则旋转后的画面会被拉伸变形。
    const swapped = this.rotateSteps === 1 || this.rotateSteps === 3;
    const cw = swapped ? h : w;
    const ch = swapped ? w : h;
    if (this.canvas.width !== cw || this.canvas.height !== ch) {
      this.canvas.width = cw;
      this.canvas.height = ch;
    }
  }

  dispose(): void {
    if (this.disposed) return;
    const gl = this.gl;
    this.disposed = true;
    if (this.tex) gl.deleteTexture(this.tex);
    if (this.quad) gl.deleteBuffer(this.quad);
    if (this.program) gl.deleteProgram(this.program);
    this.tex = null;
    this.quad = null;
    this.program = null;
  }
}
