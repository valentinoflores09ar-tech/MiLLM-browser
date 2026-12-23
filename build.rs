fn main() {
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
