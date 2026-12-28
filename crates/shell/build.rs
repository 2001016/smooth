//! Gives the program its icon, its manifest and what Explorer says about it.
fn main() {
    println!("cargo:rerun-if-changed=supersearch");
    if cfg!(windows) && std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("x86_64") {
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        let view = out.join("Smooth.Search.exe");
        let status = std::process::Command::new("cmd.exe").args(["/d", "/c", "supersearch\\build.cmd"]).arg(&view).status().expect("start C# compiler");
        assert!(status.success(), "failed to build the search view");
        // Cargo can use either build/crate-hash/out or build/crate/hash/out.
        let dest = out.ancestors().find(|d| d.file_name().is_some_and(|n| n == "build")).and_then(|d| d.parent()).expect("Cargo profile directory").join("Smooth.Search.exe");
        std::fs::copy(view, dest).expect("close the running search window before rebuilding");
    }
    println!("cargo:rerun-if-changed=res");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("res/smooth.ico")
        .set_manifest_file("res/smooth.manifest")
        .set("ProductName", "Smooth")
        .set("FileDescription", "Smooth")
        .set("CompanyName", "Smooth contributors")
        .set("OriginalFilename", "smooth.exe")
        .set("InternalName", "smooth")
        .set("LegalCopyright", "Smooth contributors, GPL-3.0");
    if let Err(e) = r.compile() {
        // The program works without it, for those who build without the resource compiler.
        println!("cargo:warning=no icon: {e}");
    }
}
