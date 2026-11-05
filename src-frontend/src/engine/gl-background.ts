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
 */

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
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_tex;
void main() {
  gl_FragColor = texture2D(u_tex, v_uv);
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
    } else {
      // 同尺寸原位更新（§10 热路径）
      gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, gl.RGBA, gl.UNSIGNED_BYTE, bitmap);
    }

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
    // canvas 跟随帧分辨率，CSS 负责拉伸铺满容器（保持由布局层控制）
    if (this.canvas.width !== w || this.canvas.height !== h) {
      this.canvas.width = w;
      this.canvas.height = h;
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
