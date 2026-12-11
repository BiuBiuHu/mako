fn main() {
    println!(
        "cargo:rustc-env=MAKO_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
}
