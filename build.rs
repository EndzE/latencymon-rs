fn main() {
    println!("cargo:rerun-if-changed=assets/app.manifest");
    println!("cargo:rerun-if-changed=assets/app-dev.manifest");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");

    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        let manifest_path = if cfg!(feature = "uac-manifest") {
            "assets/app.manifest"
        } else {
            "assets/app-dev.manifest"
        };

        // Keep the embedded manifest's 4-part Windows version in sync with Cargo.toml
        // automatically so future releases only need to bump workspace.package.version.
        let base_ver = env!("CARGO_PKG_VERSION")
            .split('-')
            .next()
            .unwrap_or("0.0.0");
        let win_ver = format!("{base_ver}.0");
        let rendered_manifest = std::fs::read_to_string(manifest_path).ok().map(|raw| {
            let needle = "<assemblyIdentity version=\"";
            if let Some(start) = raw.find(needle)
                && let Some(rel_end) = raw[start + needle.len()..].find('"')
            {
                let mut out = String::with_capacity(raw.len());
                out.push_str(&raw[..start + needle.len()]);
                out.push_str(&win_ver);
                out.push_str(&raw[start + needle.len() + rel_end..]);
                out
            } else {
                raw
            }
        });

        if let (Some(content), Ok(out_dir)) = (rendered_manifest, std::env::var("OUT_DIR")) {
            let out_path = std::path::Path::new(&out_dir).join("app.manifest");
            if std::fs::write(&out_path, content).is_ok() {
                res.set_manifest_file(out_path.to_string_lossy().as_ref());
            } else {
                res.set_manifest_file(manifest_path);
            }
        } else {
            res.set_manifest_file(manifest_path);
        }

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
