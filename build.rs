// Embeds the app icon and version info into the Windows executable. Works
// natively (rc.exe/windres) and when cross-compiling with mingw-w64's windres.
fn main() {
    println!("cargo:rerun-if-changed=packaging/icons/retroterm.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("packaging/icons/retroterm.ico")
            .set("ProductName", "retroTerm")
            .set("FileDescription", "retroTerm - a CRT terminal emulator");
        res.compile().expect("embedding Windows resources");
    }
}
