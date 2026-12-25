//! Embarque les vues, les polices et l'icone du poste C# dans le programme, depuis leur seul exemplaire.

use std::{
    env,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
};

const EXTENSIONS: [&str; 3] = ["axaml", "ttf", "png"];

fn main() -> io::Result<()> {
    let source = Path::new(&variable("CARGO_MANIFEST_DIR")).join("../../../src/Client/Radio.Client.Desktop");
    let source = source.canonicalize()?;
    let mut files = Vec::new();
    for entry in ["App.axaml", "Assets", "Controls", "Design", "Views"] {
        let path = source.join(entry);
        println!("cargo::rerun-if-changed={}", path.display());
        if path.exists() {
            collect(&path, &mut files)?;
        }
    }
    let icon = source.join("RadioPlayout.ico");
    println!("cargo::rerun-if-changed={}", icon.display());

    let mut code = String::from("pub(super) static FILES: &[(&str, &[u8])] = &[\n");
    let mut files = files
        .iter()
        .map(|file| {
            Ok((
                file.strip_prefix(&source)
                    .map_err(io::Error::other)?
                    .to_string_lossy()
                    .replace('\\', "/"),
                file,
            ))
        })
        .collect::<io::Result<Vec<_>>>()?;
    // Dans l'ordre du texte : le programme les cherche par dichotomie.
    files.sort();
    for (name, file) in files {
        let _ = writeln!(code, "    ({name:?}, include_bytes!({:?})),", file.display().to_string());
    }
    let _ = writeln!(
        code,
        "];\npub(super) static ICON: &[u8] = include_bytes!({:?});",
        icon.display().to_string()
    );
    fs::write(Path::new(&variable("OUT_DIR")).join("assets.rs"), code)?;

    // La version publiee vient de l'usine (tools/client-version.sh), comme pour le poste C#.
    println!("cargo::rerun-if-env-changed=RADIO_CLIENT_VERSION");
    let version = env::var("RADIO_CLIENT_VERSION").ok().filter(|v| !v.trim().is_empty());
    let version = version.unwrap_or_else(|| variable("CARGO_PKG_VERSION"));
    println!("cargo::rustc-env=RADIO_POST_VERSION={version}");
    if variable("CARGO_CFG_TARGET_OS") == "windows" && cfg!(windows) {
        windows_resources(&source, &version)?;
    }
    Ok(())
}

/// Icone, manifeste (echelle propre a chaque ecran, Windows 10 et 11) et proprietes du programme : ceux du poste C#.
fn windows_resources(source: &Path, version: &str) -> io::Result<()> {
    let manifest = source.join("app.manifest");
    println!("cargo::rerun-if-changed={}", manifest.display());
    let numbers = version
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|n| n.parse::<u16>().unwrap_or_default());
    let packed = numbers
        .chain(std::iter::repeat(0))
        .take(4)
        .fold(0, |all, n| (all << 16) | u64::from(n));
    winresource::WindowsResource::new()
        .set_icon(&plain(&source.join("RadioPlayout.ico")))
        .set_manifest_file(&plain(&manifest))
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed)
        .set("FileVersion", version)
        .set("ProductVersion", version)
        .set("ProductName", "Radio Playout")
        .set("CompanyName", "Radio Playout")
        .set("FileDescription", "Radio Playout")
        .set("OriginalFilename", "Radio.Client.Desktop.exe")
        .compile()
}

/// Le compilateur de ressources ne lit pas les chemins `\\\\?\\` que rend `canonicalize`.
fn plain(path: &Path) -> String {
    let path = path.display().to_string();
    path.strip_prefix(r"\\?\").map(str::to_owned).unwrap_or(path)
}

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_default()
}

fn collect(path: &Path, files: &mut Vec<PathBuf>) -> io::Result<()> {
    if path.is_dir() {
        for entry in fs::read_dir(path)? {
            collect(&entry?.path(), files)?;
        }
    } else if path.extension().and_then(|e| e.to_str()).is_some_and(|e| EXTENSIONS.contains(&e)) {
        files.push(path.to_owned());
    }
    Ok(())
}
