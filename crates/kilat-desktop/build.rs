fn main() {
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
