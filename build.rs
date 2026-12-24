//! 构建脚本：在 Windows 目标下把 assets/icon.ico 嵌入可执行文件，
//! 这样资源管理器、任务栏和快捷方式都会显示 RustFC 的应用图标。

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    res.set("ProductName", "RustFC");
    res.set("FileDescription", "RustFC - FC/NES Emulator (Rust + CPU)");
    res.set("OriginalFilename", "rustfc.exe");
    res.set("CompanyName", "RustFC");
    res.set_version_info(winresource::VersionInfo::FILEVERSION, 0x0001_0000_0000_0000);
    res.set_version_info(winresource::VersionInfo::PRODUCTVERSION, 0x0001_0000_0000_0000);
    res.set_language(0x0409);

    if let Err(e) = res.compile() {
        // 缺少 rc.exe / windres 时不阻断构建，只是 exe 不带资源图标
        println!("cargo:warning=嵌入应用图标失败（exe 将没有资源图标）: {}", e);
    }
}