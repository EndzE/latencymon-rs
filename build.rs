fn main() {
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app-dev.manifest");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        let manifest_path = if cfg!(feature = "no-uac-manifest") {
            "assets/app-dev.manifest"
        } else {
            "assets/app.manifest"
        };
        res.set_manifest_file(manifest_path);
        res.set("ProductName", "LatencyMon-RS");
        res.set(
            "FileDescription",
            "Clean-room portable Windows real-time latency monitor",
        );
        if let Err(err) = res.compile() {
            println!("cargo:warning=winresource failed to embed manifest: {err}");
        }
    }
}
