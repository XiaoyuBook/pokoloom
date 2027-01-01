//! 告诉编译器这是不是没开优化的构建：没开优化时认一张画面要慢好几倍，不许连接真机。
//! 只看断言开关不够，`-C debug-assertions=off` 的零优化构建同样慢。

fn main() {
    println!("cargo::rustc-check-cfg=cfg(slow_build)");
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var("OPT_LEVEL").is_ok_and(|level| level == "0") {
        println!("cargo::rustc-cfg=slow_build");
    }
}
