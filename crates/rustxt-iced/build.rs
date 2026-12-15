fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rerun-if-changed=../../data/icons/com.tsubaie.rustxt.ico");
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../data/icons/com.tsubaie.rustxt.ico");
        res.set("ProductName", "RusTXT");
        res.set("FileDescription", "RusTXT Plain Text Editor");
        res.compile().expect("failed to compile Windows resources");
    }
}
