use std::path::PathBuf;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico = manifest.join("../assets/rustysend.ico");
    println!("cargo:rerun-if-changed={}", ico.display());

    // Resource compilers can choke on spaces in paths (e.g. "Default Project"),
    // so stage the resources in a space-free temp directory.
    let work = std::env::temp_dir().join("rustysend_windows_res");
    std::fs::create_dir_all(&work).expect("create resource temp dir");
    let ico_local = work.join("rustysend.ico");
    std::fs::copy(&ico, &ico_local).expect("copy icon");

    let rc = work.join("app.rc");
    let rc_text = format!(
        concat!(
            "1 ICON \"{}\"\n",
            "1 VERSIONINFO\n",
            "FILEVERSION 1,0,0,0\n",
            "PRODUCTVERSION 1,0,0,0\n",
            "FILEOS 0x40004\n",
            "FILETYPE 0x1\n",
            "BEGIN\n",
            "  BLOCK \"StringFileInfo\"\n",
            "  BEGIN\n",
            "    BLOCK \"040904b0\"\n",
            "    BEGIN\n",
            "      VALUE \"CompanyName\", \"ra_rear\"\n",
            "      VALUE \"FileDescription\", \"RustySend\"\n",
            "      VALUE \"FileVersion\", \"1.0.0.0\"\n",
            "      VALUE \"InternalName\", \"RustySend\"\n",
            "      VALUE \"LegalCopyright\", \"MIT License\"\n",
            "      VALUE \"OriginalFilename\", \"RustySend.exe\"\n",
            "      VALUE \"ProductName\", \"RustySend\"\n",
            "      VALUE \"ProductVersion\", \"1.0.0.0\"\n",
            "    END\n",
            "  END\n",
            "  BLOCK \"VarFileInfo\"\n",
            "  BEGIN\n",
            "    VALUE \"Translation\", 0x409, 1200\n",
            "  END\n",
            "END\n"
        ),
        ico_local.to_string_lossy().replace('\\', "\\\\")
    );
    std::fs::write(&rc, rc_text).expect("write resource script");

    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") {
        // Invoke windres directly: embed-resource expects a prefixed
        // x86_64-w64-mingw32-windres that some MinGW distributions lack.
        let obj = work.join("app_res.o");
        let status = std::process::Command::new("windres")
            .arg("-i")
            .arg(&rc)
            .arg("-o")
            .arg(&obj)
            .arg("--input-format=rc")
            .arg("--output-format=coff")
            .status()
            .expect("failed to run windres (is the MinGW bin directory on PATH?)");
        assert!(status.success(), "windres failed to compile resources");
        println!("cargo:rustc-link-arg={}", obj.display());
    } else {
        // MSVC: embed-resource locates rc.exe/llvm-rc.
        let _ = embed_resource::compile(&rc, embed_resource::NONE);
    }
}
