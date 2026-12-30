//! Which Ashlar this is. `bundle.sh` gives the build and its day.

pub const NUMBER: &str = env!("CARGO_PKG_VERSION");

/// The number of commits before this build, and the short name of the last
/// one, such as "57 (b6fd812)". A build without `bundle.sh` has none.
pub const BUILD: Option<&str> = option_env!("ASHLAR_BUILD");

/// Such as "30 Dec 2026".
pub const DAY: Option<&str> = option_env!("ASHLAR_DAY");

/// What comes after the number of the version.
pub fn details() -> String {
    match (BUILD, DAY) {
        (Some(build), Some(day)) => format!("Build {build}, {day}"),
        _ => "A build for development".into(),
    }
}
