//! Embed the Azure icon and version info into the Windows executable.
//! On non-Windows hosts (or a cross-check without a resource compiler) this
//! step is skipped so `cargo check` still works.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico");
    res.set("ProductName", "Azure");
    res.set("FileDescription", "Azure - a light Discord client");
    res.set("ProductVersion", "0.1.0");
    res.set("FileVersion", "0.1.0.0");
    res.set("CompanyName", "frz");
    res.set("LegalCopyright", "Made by frz");
    res.set("OriginalFilename", "azure.exe");

    if let Err(err) = res.compile() {
        println!(
            "cargo:warning=Could not embed the Windows icon resource ({err}). \
             Install the Windows SDK / Visual Studio Build Tools and rebuild on Windows."
        );
    }
}
