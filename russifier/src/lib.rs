pub mod files;
pub mod install;
#[cfg(target_os = "macos")]
pub mod macos;
pub mod manifest;
pub mod menu;
pub mod package;
pub mod windows;

#[cfg(target_os = "macos")]
pub use macos as platform;
#[cfg(target_os = "windows")]
pub use windows as platform;

// Errors are shown to the user as they are, in Russian.
pub type Result<T> = std::result::Result<T, String>;
