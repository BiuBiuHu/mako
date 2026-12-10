fn main() {
    println!(
        "cargo:rustc-env=HAN_AGENT_TARGET={}",
        std::env::var("TARGET").unwrap()
    );
}
