pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub fn about() -> String {
    format!("Orin scripting language {}", VERSION)
}