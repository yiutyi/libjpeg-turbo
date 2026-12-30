# 第三方依赖的本地补丁

这里的源码都是**已经打过补丁的 vendored 副本**（直接参与编译），
`patches/*.patch` 只是记录相对上游基线的改动，供升级依赖时对照/回滚。
脚本 `scripts/verify-patches.sh` 用反向 dry-run 校验补丁与当前源码一致。

| 文件 | 目标 | 改动 | 原因 |
| --- | --- | --- | --- |
| `01-gpui_windows-disable-update-check.patch` | `third-party/zed/crates/gpui_windows/src/direct_write.rs` | 构造期 `GetSystemFontCollection(true, …)` → `false`；`select_and_cache_font` 缺失字体回退分支同样不再强刷缓存 | 启动/缺失字体时不重建 DirectWrite 系统字体缓存，避免同步卡住 UI 线程 |
| `02-gpui_windows-debug-embed-shaders.patch` | `third-party/zed/crates/gpui_windows/src/{directx_renderer.rs,build.rs}` | debug 构建用 `include_str!` 把 HLSL 编进二进制，再用 `D3DCompile` 内存编译；非 Windows 主机交叉编译 release 时置 `gpui_runtime_shaders`，同样走运行时编译 | 原实现从 `CARGO_MANIFEST_DIR` 读源码目录，exe 换机器运行会 panic；Linux 上交叉编译 release 时无法运行 `fxc.exe` |
| `03-gpui_windows-direct-manipulation-optional.patch` | `third-party/zed/crates/gpui_windows/src/{window,events}.rs` | `DirectManipulationHandler` 改为 `Option`，初始化失败只 warn | Wine / Server Core / 精简触摸栈下窗口仍能打开，触控板手势降级 |
| `04-unrar_sys-cross-compile-isnt.patch` | `third-party/unrar_sys/build.rs` | 从 `FILES` 移除 `isnt`，仅在 `CARGO_CFG_TARGET_OS == windows` 时追加 `vendor/unrar/isnt.cpp` | `cfg!(windows)` 取的是编译脚本所在宿主机；Linux 交叉编译 Windows 时会漏编 `isnt.cpp` |

## 应用 / 回滚

补丁已随源码提交，无需每次构建手动 `patch`。需要还原某个文件时：

```bash
cd turboview
patch -p1 -R < third-party/patches/03-gpui_windows-direct-manipulation-optional.patch
```

校验全部补丁：

```bash
bash scripts/verify-patches.sh        # Linux / macOS / Git Bash
```

## zed 源码裁剪

`third-party/zed` 原先是从 Zed 编辑器仓库整仓拷入（约 84MB、4300+ 文件）。
现在只保留 `gpui` / `gpui_windows` 在 `cargo metadata` 依赖图中可达的 13 个 crate
（`collections`, `gpui`, `gpui_macros`, `gpui_shared_string`, `gpui_util`,
`gpui_windows`, `http_client`, `refineable`, `refineable/derive_refineable`,
`scheduler`, `sum_tree`, `ztracing`, `ztracing_macro`），其余 237 个 crate 与
`docs/ assets/ extensions/ script/ ci/ legal/ nix/ tooling/` 等非编译目录已删除，
`third-party/zed/Cargo.toml` 的 `members` 同步收窄。裁剪后约 6.4MB、348 个文件。
重新生成 `Cargo.lock` 或升级 gpui 时，若新增了 workspace 内 path 依赖，需要把对应
crate 加回 `members` 并从上游拷回。