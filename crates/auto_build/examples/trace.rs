//! 仅允许非破坏标定，统一走施工安全门禁。
fn main() -> Result<(), String> {
    auto_build::cli::calibrate(false, std::env::args().skip(1).collect())
}
