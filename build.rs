fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "windows" {
        // Export `shutdown` via .def without colliding with Winsock's `shutdown` symbol.
        let def =
            std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("exports.def");
        println!("cargo:rerun-if-changed=exports.def");
        println!("cargo:rustc-cdylib-link-arg={}", def.display());
    }

    println!("cargo:rerun-if-changed=third_party/quickjs/qjs_bridge.c");
    println!("cargo:rerun-if-changed=config/rules.json");
    let mut build = cc::Build::new();
    build
        .include("third_party/quickjs")
        .file("third_party/quickjs/dtoa.c")
        .file("third_party/quickjs/libregexp.c")
        .file("third_party/quickjs/libunicode.c")
        .file("third_party/quickjs/quickjs.c")
        .file("third_party/quickjs/qjs_bridge.c")
        .define("_GNU_SOURCE", None)
        .define("QUICKJS_NG_BUILD", None)
        .flag_if_supported("-Os")
        .flag_if_supported("-ffunction-sections")
        .flag_if_supported("-fdata-sections")
        .warnings(false);

    if target_os == "windows" {
        build
            .define("WIN32_LEAN_AND_MEAN", None)
            .define("_WIN32_WINNT", Some("0x0601"));
    }

    build.compile("quickjs_ng");
}
