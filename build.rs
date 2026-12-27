fn main() {
    println!("cargo:rerun-if-changed=ui/chrome.slint");
    println!("cargo:rerun-if-changed=assets/fonts/Lato-Regular.ttf");

    let config = slint_build::CompilerConfiguration::new()
        .embed_resources(slint_build::EmbedResourcesKind::EmbedForSoftwareRenderer);
    if let Err(err) = slint_build::compile_with_config("ui/chrome.slint", config) {
        eprintln!("Error compilando ui/chrome.slint: {err}");
        std::process::exit(1);
    }

    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=assets/millm-browser.ico");
        let icon = std::path::Path::new("assets/millm-browser.ico");
        if icon.exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/millm-browser.ico");
            if let Err(err) = res.compile() {
                println!("cargo:warning=No se pudo incrustar el icono de Windows: {err}");
            }
        }
    }
}
