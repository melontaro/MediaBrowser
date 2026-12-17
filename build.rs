fn main() {
    println!("cargo:rerun-if-changed=native/recycle.cpp");
    println!("cargo:rustc-link-lib=shell32");
    println!("cargo:rerun-if-changed=native/codecs.cpp");
    cc::Build::new()
        .cpp(true)
        .std("c++17")
        .file("native/codecs.cpp")
        .file("native/recycle.cpp")
        .compile("codecs");
    for lib in ["ole32", "windowscodecs", "mfplat", "mfuuid", "mfreadwrite"] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
