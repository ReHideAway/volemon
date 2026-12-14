// GUI (volemon) にアイコンとバージョン情報を埋め込む
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=volemon.rc");
    println!("cargo:rerun-if-changed=ui/icons/volemon.ico");

    let major = env::var("CARGO_PKG_VERSION_MAJOR").unwrap();
    let minor = env::var("CARGO_PKG_VERSION_MINOR").unwrap();
    let patch = env::var("CARGO_PKG_VERSION_PATCH").unwrap();
    let name = env::var("CARGO_PKG_NAME").unwrap();
    let desc = env::var("CARGO_PKG_DESCRIPTION").unwrap();

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let header = format!(
        "#define VER_FILEVERSION {major},{minor},{patch},0\r\n\
         #define VER_FILEVERSION_STR \"{major}.{minor}.{patch}.0\"\r\n\
         #define VER_PRODUCTNAME_STR \"{name}\"\r\n\
         #define VER_FILEDESCRIPTION_STR \"{desc}\"\r\n"
    );
    fs::write(out_dir.join("version.h"), header).unwrap();

    let out_dir_str = out_dir.to_str().unwrap();
    embed_resource::compile_for(
        "volemon.rc",
        ["volemon"],
        embed_resource::ParamsIncludeDirs(&[out_dir_str]),
    )
    .manifest_optional()
    .unwrap();
}
