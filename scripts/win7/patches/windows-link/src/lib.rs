#![no_std]
//! Win7 兼容版 `windows-link`（`[patch.crates-io]` 用，**只由 win7 构建脚本注入**）。
//!
//! # 为什么存在
//!
//! windows-rs 从 0.62 / windows-sys 从 0.61 起，Win32 元数据把这几个经典 COM
//! 函数的宿主 DLL 从 `ole32.dll` 改写成了 `combase.dll`：
//!
//! | 函数 | windows-sys 0.59.0 | windows 0.62.2 / windows-sys 0.61.2 |
//! |---|---|---|
//! | `CoTaskMemAlloc` / `CoTaskMemFree` / `CoTaskMemRealloc` | `ole32.dll` | `combase.dll` |
//! | `CoCreateFreeThreadedMarshaler` | `ole32.dll` | `combase.dll` |
//! | `CoCreateInstance` 等其余 COM | `ole32.dll` | `ole32.dll`（未变） |
//!
//! `combase.dll` 是 Win8+ 才引入的，Win7 没有；OS 加载器在 `main` 之前解析导入表
//! 就会中止进程。而上述函数在 Win7 的 `ole32.dll` 里全都有。
//!
//! # 这个 crate 做什么 / 不做什么
//!
//! - **做**：在 `link!` 宏展开时，把这几个符号的 raw-dylib 导入名从
//!   `"combase.dll"` 改回 `"ole32.dll"`。纯编译期「改链接输入」，产物里只有
//!   对系统自带 `ole32.dll` 的正常导入。
//! - **不做**：不生成/分发任何 DLL，不往 exe 同目录放同名文件，不伪造
//!   `api-ms-win-*` API set 映射，不写 SxS manifest，不碰注册表。
//! - **不做**：不 blanket 重定向 `combase.dll`。Win8+ 新增的 combase-only 符号
//!   （`CoIncrementMTAUsage`、`RoGetActivationFactory` 等）在 Win7 的 ole32 里
//!   **不存在**，悄悄指过去只会把加载期错误换成更难查的「找不到输入点」。
//!   这些符号保持原样，由 `build-win7.bat` 的导入表校验显式暴露。
//!
//! # 适用范围
//!
//! 由 `scripts/win7/build-win7.bat` 通过 `cargo --config <win7 config>` 注入
//! `[patch.crates-io]`，根 `Cargo.toml` 与 Win10/11 构建脚本**完全不引用**。
//! 版本号须与 `windows-core 0.62.2` / `windows-sys 0.61.2` /
//! `windows-result 0.4.1` 要求的 `^0.2.1` 一致。

// ── 顶层：只做「宿主 DLL 名」的判定，实际属性生成交给 __emit_link ──────────
// __emit_link 按目标架构分三个版本，避免把下面这些 arm 复制三遍。

/// 与 `windows-link 0.2.1` 同签名；仅重定向白名单内的经典 COM 符号。
#[macro_export]
macro_rules! link {
    ("combase.dll" $abi:literal $($ln:literal)? fn CoTaskMemAlloc($($a:tt)*) $($tail:tt)*) => {
        $crate::__emit_link!("ole32.dll" $abi $($ln)? fn CoTaskMemAlloc($($a)*) $($tail)*);
    };
    ("combase.dll" $abi:literal $($ln:literal)? fn CoTaskMemFree($($a:tt)*) $($tail:tt)*) => {
        $crate::__emit_link!("ole32.dll" $abi $($ln)? fn CoTaskMemFree($($a)*) $($tail)*);
    };
    ("combase.dll" $abi:literal $($ln:literal)? fn CoTaskMemRealloc($($a:tt)*) $($tail:tt)*) => {
        $crate::__emit_link!("ole32.dll" $abi $($ln)? fn CoTaskMemRealloc($($a)*) $($tail)*);
    };
    ("combase.dll" $abi:literal $($ln:literal)? fn CoCreateFreeThreadedMarshaler($($a:tt)*) $($tail:tt)*) => {
        $crate::__emit_link!("ole32.dll" $abi $($ln)? fn CoCreateFreeThreadedMarshaler($($a)*) $($tail)*);
    };
    ("combase.dll" $abi:literal $($ln:literal)? fn CoCreateInstance($($a:tt)*) $($tail:tt)*) => {
        $crate::__emit_link!("ole32.dll" $abi $($ln)? fn CoCreateInstance($($a)*) $($tail)*);
    };
    ($library:literal $abi:literal $($ln:literal)? fn $($function:tt)*) => {
        $crate::__emit_link!($library $abi $($ln)? fn $($function)*);
    };
}

// ── 属性生成：与 windows-link 0.2.1 逐字等价（windows x86）────────────────
#[cfg(all(windows, target_arch = "x86"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __emit_link {
    ($library:literal $abi:literal $($ln:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim", import_name_type = "undecorated")]
        extern $abi {
            $(#[link_name=$ln])?
            pub fn $($function)*;
        }
    );
}

// ── 属性生成：与 windows-link 0.2.1 逐字等价（windows x64/arm64）──────────
#[cfg(all(windows, not(target_arch = "x86")))]
#[doc(hidden)]
#[macro_export]
macro_rules! __emit_link {
    ($library:literal $abi:literal $($ln:literal)? fn $($function:tt)*) => (
        #[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
        extern $abi {
            $(#[link_name=$ln])?
            pub fn $($function)*;
        }
    );
}

// ── 非 Windows 目标：原 crate 不产生 #[link]，保持一致 ────────────────────
#[cfg(not(windows))]
#[doc(hidden)]
#[macro_export]
macro_rules! __emit_link {
    ($library:literal $abi:literal $($ln:literal)? fn $($function:tt)*) => (
        extern $abi {
            $(#[link_name=$ln])?
            pub fn $($function)*;
        }
    );
}
