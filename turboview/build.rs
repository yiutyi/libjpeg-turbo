use std::path::PathBuf;
use std::process::Command;

fn main() {
    // turbo 模块和 libjpeg-turbo 静态库只用于 Windows 目标；其他平台仅运行
    // 跨平台纯逻辑单元测试，不应要求提前生成 turbojpeg-static.lib。
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // libjpeg-turbo 3.2.2 SIMD 静态库由 scripts/build-turbojpeg.bat 构建到
    // <repo>/build-turbo/turbojpeg-static.lib（NASM AVX2/SSE2 汇编全量编入，
    // WITH_CRT_DLL=OFF 静态 CRT，与 Rust /MT 及 unrar_sys 保持一致）。
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let libjpeg_root = manifest_dir
        .parent()
        .expect("turboview must live inside the libjpeg-turbo checkout");
    // 允许用环境变量指向预编译的静态库目录（便于独立仓库 / 缓存构建）。
    let lib_dir = std::env::var_os("TURBOJPEG_LIB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| libjpeg_root.join("build-turbo"));
    let lib_file = lib_dir.join("turbojpeg-static.lib");

    if !lib_file.exists() {
        panic!(
            "turbojpeg static library not found at {}. \
             Run scripts\\build-turbojpeg.bat first (or set TURBOJPEG_LIB_DIR).",
            lib_file.display()
        );
    }

    println!("cargo:rerun-if-env-changed=TURBOJPEG_LIB_DIR");
    println!("cargo:rerun-if-changed={}", lib_file.display());
    println!("cargo:rustc-link-search=native={}", lib_dir.display());

    // GPUI's Windows backend loads RT_ICON resource ID 1 from the executable
    // (LoadImageW(module, MAKEINTRESOURCE(1), IMAGE_ICON, ...)). Without this
    // resource the window class receives a null HICON, so the taskbar is blank.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon = manifest_dir.join("assets").join("turboview.ico");
        if !icon.exists() {
            // 图标缺失不应阻断开发构建：给出警告，仅跳过资源嵌入。
            println!(
                "cargo:warning=Windows application icon is missing: {}; building without icon resource",
                icon.display()
            );
            return;
        }
        println!("cargo:rerun-if-changed={}", icon.display());

        let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR is set"));
        let rc_file = out_dir.join("turboview-icon.rc");
        let res_file = out_dir.join("turboview-icon.res");
        let icon_path = icon.to_string_lossy().replace('\\', "/");
        let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
        let mut parts = version.split('.').map(|p| {
            p.split(['-', '+'])
                .next()
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0)
        });
        let (ver_major, ver_minor, ver_patch) = (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        );
        // 图标 + VERSIONINFO：Windows 属性页/资源管理器显示产品名与版本号，
        // GitHub Actions 的 release 包也能通过文件属性直接核对版本。
        let rc_content = format!(
            "1 ICON \"{icon_path}\"\n\
             \n\
             1 VERSIONINFO\n\
             FILEVERSION {ver_major},{ver_minor},{ver_patch},0\n\
             PRODUCTVERSION {ver_major},{ver_minor},{ver_patch},0\n\
             FILEFLAGSMASK 0x3fL\n\
             FILEFLAGS 0x0L\n\
             FILEOS 0x40004L\n\
             FILETYPE 0x1L\n\
             FILESUBTYPE 0x0L\n\
             BEGIN\n\
             BLOCK \"StringFileInfo\"\n\
             BEGIN\n\
             BLOCK \"040904b0\"\n\
             BEGIN\n\
             VALUE \"CompanyName\", \"TurboView\"\n\
             VALUE \"FileDescription\", \"TurboView image viewer\"\n\
             VALUE \"FileVersion\", \"{version}\"\n\
             VALUE \"InternalName\", \"TurboView\"\n\
             VALUE \"OriginalFilename\", \"turboview.exe\"\n\
             VALUE \"ProductName\", \"TurboView\"\n\
             VALUE \"ProductVersion\", \"{version}\"\n\
             END\n\
             END\n\
             BLOCK \"VarFileInfo\"\n\
             BEGIN\n\
             VALUE \"Translation\", 0x409, 1200\n\
             END\n\
             END\n"
        );
        std::fs::write(&rc_file, rc_content).expect("write Windows resource script");
        // 交叉编译或未在 VS 开发者命令行里运行时 rc.exe 可能找不到；
        // 失败时降级为警告，不阻断构建（仅损失 exe 图标资源）。
        match Command::new("rc.exe")
            .arg("/nologo")
            .arg("/fo")
            .arg(&res_file)
            .arg(&rc_file)
            .status()
        {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg-bin=turboview={}", res_file.display());
            }
            Ok(status) => {
                println!(
                    "cargo:warning=rc.exe exited with {status}; building without icon resource"
                );
            }
            Err(err) => {
                println!(
                    "cargo:warning=failed to run rc.exe ({err}); building without icon resource"
                );
            }
        }
    }
    // 注意：链接指令由 src/turbo.rs 的 #[link(..., modifiers = "-bundle")]
    // 提供，不在这里发 rustc-link-lib —— 与命令行 -l 的修饰符冲突会让 rustc
    // 报 "overriding linking modifiers from command line is not supported"。
    // -bundle 防止静态库被捆绑进 rlib（MSVC link.exe 无法从 rlib 内的嵌套
    // 归档提取符号，会报 LNK2019），改为直接出现在最终链接命令行。
}
