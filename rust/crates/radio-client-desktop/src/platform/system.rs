//! Le systeme et sa version, comme `RuntimeInformation.OSDescription` les ecrit : « Microsoft Windows 10.0.26100 », « Debian GNU/Linux 13 (trixie) ».

#[cfg(windows)]
pub fn description() -> Option<String> {
    use windows::{Wdk::System::SystemServices::RtlGetVersion, Win32::System::SystemInformation::OSVERSIONINFOW};

    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: la structure annonce sa taille et vit pendant l'appel.
    unsafe { RtlGetVersion(&raw mut version) }.ok().ok()?;
    let numbers = (version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber);
    Some(format!("Microsoft Windows {}.{}.{}", numbers.0, numbers.1, numbers.2))
}

#[cfg(target_os = "macos")]
pub fn description() -> Option<String> {
    let file = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let version = file.split("<key>ProductVersion</key>").nth(1)?;
    let version = version.split_once("<string>")?.1.split_once("</string>")?.0;
    Some(format!("macOS {version}"))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn description() -> Option<String> {
    let file = std::fs::read_to_string("/etc/os-release").ok()?;
    let name = file.lines().find_map(|line| line.strip_prefix("PRETTY_NAME="))?;
    Some(name.trim_matches('"').to_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_system_says_its_name_and_version() {
        let description = super::description().unwrap();
        assert!(
            description.chars().any(|c| c.is_ascii_digit()) && description.contains(' '),
            "{description}"
        );
    }
}
