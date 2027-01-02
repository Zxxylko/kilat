fn main() {
    let build_epoch = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    println!("cargo:rustc-env=KILAT_BUILD_EPOCH={build_epoch}");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/kilat.ico");
        res.set("ProductName", "Kilat");
        res.set("FileDescription", "Kilat E2EE Messenger");
        res.set("LegalCopyright", "Kilat");
        let _ = res.compile();
    }
}
