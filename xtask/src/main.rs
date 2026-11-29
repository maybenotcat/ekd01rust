//! Host-side build and packaging commands. No Python is required.
mod build;
mod elf;
mod package;
#[cfg(test)]
use ekd01_board::flash_profile as sfi_profile;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
};
type Result<T> = std::result::Result<T, String>;
fn read(path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn run() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut args = std::env::args_os().skip(1);
    let command = args.next().unwrap_or_else(|| "help".into());
    if matches!(command.to_str(), Some("help" | "--help" | "-h")) {
        println!(
            "cargo xtask build [--variant can|uart] [--offline] [--out DIRECTORY]\n\
                  cargo xtask pack [--elf FILE] [--boot-elf FILE] [--out DIRECTORY] [--identity FILE]\n\n\
                  build: compile release firmware and create a flash kit\n\
                  pack: package an existing ELF without rebuilding\n\
                  Default build: CAN. Kits: target/flash-kit-can and target/flash-kit-uart."
        );
        return Ok(());
    }
    let build = match command.to_str() {
        Some("build") => true,
        Some("pack") => false,
        _ => {
            return Err(format!(
                "Unknown command: {} (use cargo xtask help)",
                command.to_string_lossy()
            ));
        }
    };
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map(|path| {
            if path.is_absolute() {
                path
            } else {
                root.join(path)
            }
        })
        .unwrap_or_else(|| root.join("target"));
    let mut elf = target.join("armv5te-none-eabi/release/ekd01rust");
    let mut boot_elf = target.join("thumbv5te-none-eabi/release/ekd01-bootloader");
    let mut output = None;
    let mut variant = String::from("can");
    let mut identity = root.join("build/generated/build-id.json");
    let mut offline = false;
    while let Some(argument) = args.next() {
        match argument.to_str() {
            Some("--offline") if build => offline = true,
            Some("--variant") if build => {
                variant = args
                    .next()
                    .and_then(|value| value.into_string().ok())
                    .ok_or("Missing --variant can|uart")?;
                if !matches!(variant.as_str(), "can" | "uart") {
                    return Err("--variant must be can or uart".into());
                }
            }
            Some("--elf") if !build => {
                elf = args.next().map(PathBuf::from).ok_or("Missing --elf FILE")?
            }
            Some("--boot-elf") if !build => {
                boot_elf = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or("Missing --boot-elf FILE")?
            }
            Some("--out") => {
                output = Some(
                    args.next()
                        .map(PathBuf::from)
                        .ok_or("Missing --out DIRECTORY")?,
                )
            }
            Some("--identity") if !build => {
                identity = args
                    .next()
                    .map(PathBuf::from)
                    .ok_or("Missing --identity FILE")?
            }
            _ => return Err(format!("Unknown option: {}", argument.to_string_lossy())),
        }
    }
    if build {
        build::firmware(root, offline, &variant)?;
        identity = root.join(format!("build/generated/build-id-{variant}.json"));
        // Retain each ELF and its matching identity before building another profile.
        let archive = target.join("variants").join(&variant);
        std::fs::create_dir_all(&archive).map_err(|error| error.to_string())?;
        std::fs::copy(&elf, archive.join("ekd01rust")).map_err(|error| error.to_string())?;
        std::fs::copy(&identity, archive.join("build-id.json"))
            .map_err(|error| error.to_string())?;
    }
    let output = output.unwrap_or_else(|| {
        if build {
            target.join(format!("flash-kit-{variant}"))
        } else {
            target.join("flash-kit")
        }
    });
    package::pack(root, &elf, &boot_elf, &output, &identity)
}
fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("xtask: {error}");
            ExitCode::FAILURE
        }
    }
}
