fn main() {
    for icon in ["icon.ico", "tray-ok.ico", "tray-error.ico"] {
        println!("cargo:rerun-if-changed=assets/{icon}");
    }
    embed_resource::compile("assets/app.rc", embed_resource::NONE)
        .manifest_required()
        .expect("无法编译图标资源");
}
