// 防止 release 构建出现控制台黑窗（文档 §14.2 风险表最后一项）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    drafftink_whiteboard::run()
}
