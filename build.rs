#[path = "build/outline.rs"]
mod outline;
// Embeds the app icon (assets/logo/enquadre.ico) in Enquadre.exe on Windows hosts, so Explorer,
// the taskbar and Alt+Tab show the Crop mark. Linux preview builds skip it.
fn main() {
    let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    outline::generate(&output);
    let base = "assets/fonts/Inter-Medium.ttf";
    println!("cargo:rerun-if-changed={base}");
    let medium = std::fs::read(base).expect("read bundled Inter Medium");
    // Spend more time compressing at build time. The runtime still reads raw DEFLATE.
    let mut compressor = libdeflater::Compressor::new(libdeflater::CompressionLvl::best());
    let mut write_asset = |name: String, bytes: &[u8]| {
        let size = u32::try_from(bytes.len()).expect("bundled asset size fits u32");
        let mut compressed = vec![0; 4 + compressor.deflate_compress_bound(bytes.len())];
        compressed[..4].copy_from_slice(&size.to_le_bytes());
        let length = compressor
            .deflate_compress(bytes, &mut compressed[4..])
            .expect("compress bundled asset");
        std::fs::write(output.join(name), &compressed[..4 + length]).expect("write compressed asset");
    };
    for (name, bytes) in [
        ("Inter-Medium", medium.as_slice()),
        ("ioskeley-mono-medium", include_bytes!("assets/fonts/ioskeley-mono-medium.ttf").as_slice()),
    ] {
        write_asset(format!("{name}.deflate"), bytes);
    }
    for weight in ["Inter-Regular", "Inter-SemiBold"] {
        let path = format!("assets/fonts/{weight}.ttf");
        println!("cargo:rerun-if-changed={path}");
        let face = std::fs::read(path).expect("read bundled Inter weight");
        let mut delta = Vec::new();
        bsdiff::diff(&medium, &face, &mut delta).expect("compute bundled font delta");
        write_asset(format!("{weight}.delta"), &delta);
    }

    println!("cargo:rerun-if-env-changed=ENQUADRE_UPDATE_PUBKEY");
    println!("cargo:rerun-if-changed=packaging/update.pub");
    let update_pubkey = std::env::var("ENQUADRE_UPDATE_PUBKEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            std::fs::read_to_string("packaging/update.pub").ok().and_then(|text| {
                text.lines()
                    .map(str::trim)
                    .find(|line| {
                        !line.is_empty()
                            && !line.starts_with('#')
                            && !line.starts_with("untrusted comment:")
                    })
                    .map(str::to_owned)
            })
        })
        .unwrap_or_default();
    println!("cargo:rustc-env=ENQUADRE_EMBEDDED_UPDATE_PUBKEY={update_pubkey}");

    // SVGs share tags and attributes, so compress them together while preserving every byte.
    println!("cargo:rerun-if-changed=assets/icons");
    let mut paths: Vec<_> = std::fs::read_dir("assets/icons")
        .expect("read bundled icons")
        .map(|entry| entry.expect("read icon entry").path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "svg"))
        .collect();
    paths.sort();
    let mut icons = Vec::new();
    let mut index = String::from("const ICONS: &[(&str, std::ops::Range<usize>)] = &[\n");
    for path in paths {
        let name = path.file_name().unwrap().to_str().expect("UTF-8 icon filename");
        let start = icons.len();
        icons.extend(std::fs::read(&path).expect("read bundled icon"));
        index.push_str(&format!("({name:?}, {start}..{}),\n", icons.len()));
    }
    index.push_str("];\n");
    std::fs::write(output.join("icons.rs"), index).expect("write icon index");
    write_asset("icons.deflate".into(), &icons);

    println!("cargo:rerun-if-changed=assets/logo/enquadre.ico");
    println!("cargo:rerun-if-changed=assets/logo/tray.ico");
    println!("cargo:rerun-if-changed=assets/enquadre.manifest");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_manifest_file("assets/enquadre.manifest");
        resource.set_icon("assets/logo/enquadre.ico");
        resource.set_icon_with_id("assets/logo/tray.ico", "2");
        // File properties: the version comes from Cargo.toml; these name it as the app.
        resource.set("ProductName", "Enquadre");
        resource.set("FileDescription", "Enquadre");
        resource.set("LegalCopyright", "Copyright (c) 2026 Microck");
        resource.compile().expect("compile Windows resources");
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
            // Windows 10 and later provide the UCRT. The compiler runtime stays statically linked.
            println!("cargo:rustc-link-arg=/NODEFAULTLIB:libucrt.lib");
            println!("cargo:rustc-link-arg=ucrt.lib");
            // Only editor processes need the graphics and text stacks. The tray loads WinHTTP
            // on its first network request. Let the Windows loader resolve these on first use.
            println!("cargo:rustc-link-lib=delayimp");
            for dll in ["d3d11", "dcomp", "dwrite", "dxgi", "icuuc", "winhttp", "winmm"] {
                println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}.dll");
            }
        }
    }
}
