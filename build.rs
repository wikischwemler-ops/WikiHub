// Embeds the program icon and version info.
fn main() {
    println!("cargo:rerun-if-changed=packaging/wikihub.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("packaging/wikihub.ico");
        res.set("ProductName", "WikiHub");
        res.set("FileDescription", "WikiHub");
        if let Err(e) = res.compile() {
            println!("cargo:warning=icon not embedded: {e}");
        }
    }
}
