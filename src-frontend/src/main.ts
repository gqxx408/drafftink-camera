import { createApp } from 'vue'
import App from './App.vue'
import './style.css'
import { installDiagnostics } from './lib/diagnostics'

// 必须在 mount 之前装：JS 线程一旦被同步逻辑占死，Rust→JS 的 IPC 响应就送不回来，
// 只有把 console/异常转发进 Rust 日志，才能在同一个时间线上看出卡点。
installDiagnostics()

createApp(App).mount('#app')
