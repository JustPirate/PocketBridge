use std::path::PathBuf;

use anyhow::{Context, Result};
use pocketbridge_core::RuntimeProvisioner;

const EMBEDDED_AOA_UDEV_RULES: &str = r#"# PocketBridge Android Open Accessory (AOA 2.0) & Android USB udev rules
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d00", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d01", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d02", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d03", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d04", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", ATTR{idProduct}=="2d05", MODE="0660", TAG+="uaccess"
# Common Android OEM USB Vendor IDs for AOA mode initiation
SUBSYSTEM=="usb", ATTR{idVendor}=="04e8", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="18d1", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="22b8", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="2717", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="2a70", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="0bb4", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="12d1", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="1004", MODE="0660", TAG+="uaccess"
SUBSYSTEM=="usb", ATTR{idVendor}=="0fce", MODE="0660", TAG+="uaccess"
"#;

pub async fn run(install_udev: bool, skip_downloads: bool) -> Result<()> {
    let provisioner = RuntimeProvisioner::new();

    println!("PocketBridge First-Run Runtime Provisioner & Setup");
    println!("==========================================================================");
    println!("Base Directory: {}", provisioner.base_dir().display());

    // 1. Default config.json
    let cfg_path = provisioner
        .ensure_default_config()
        .context("Failed to initialize default config.json")?;
    println!("[1/4] Config:          {}", cfg_path.display());

    // 2. Bundled plugins
    let extracted_plugins = provisioner
        .extract_bundled_plugins(None)
        .context("Failed to extract bundled plugins")?;
    if extracted_plugins.is_empty() {
        println!("[2/4] Bundled Plugins: none discovered in search paths (check POCKETBRIDGE_PLUGINS_DIR)");
    } else {
        println!(
            "[2/4] Bundled Plugins: extracted {} ({})",
            extracted_plugins.len(),
            extracted_plugins.join(", ")
        );
    }

    // 3. llama.cpp & ffmpeg binaries
    if skip_downloads {
        let llama = provisioner.resolve_llama_cli();
        let ffmpeg = provisioner.resolve_ffmpeg();
        println!(
            "[3/4] Runtime Bins:    llama-cli={}, ffmpeg={} (--skip-downloads)",
            llama
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "missing".into()),
            ffmpeg
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| "missing".into()),
        );
    } else {
        println!("[3/4] Runtime Bins:    checking/provisioning llama-cli and ffmpeg...");
        match provisioner.provision_llama_runtime(None).await {
            Ok(p) => println!("      • llama-cli: {}", p.display()),
            Err(e) => println!("      • llama-cli: not provisioned ({e})"),
        }
        match provisioner.provision_ffmpeg(None).await {
            Ok(p) => println!("      • ffmpeg:    {}", p.display()),
            Err(e) => println!("      • ffmpeg:    not provisioned ({e})"),
        }
    }

    // 4. Udev rule check / install
    let udev_ok = RuntimeProvisioner::check_udev_rule_installed();
    if install_udev {
        install_aoa_udev_rule().await?;
        println!("[4/4] USB AOA udev:    installed /etc/udev/rules.d/99-pocketbridge-aoa.rules");
    } else if udev_ok {
        println!("[4/4] USB AOA udev:    installed ✅");
    } else {
        println!("[4/4] USB AOA udev:    not installed (run `pocketbridge setup --install-udev` for rootless USB AOA)");
    }

    println!("==========================================================================");
    Ok(())
}

fn read_udev_rule_contents() -> String {
    let candidates = [
        PathBuf::from("packaging/linux/99-pocketbridge-aoa.rules"),
        PathBuf::from("../packaging/linux/99-pocketbridge-aoa.rules"),
        PathBuf::from("/usr/share/pocketbridge/99-pocketbridge-aoa.rules"),
    ];
    for p in candidates {
        if let Ok(text) = std::fs::read_to_string(&p) {
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    EMBEDDED_AOA_UDEV_RULES.to_string()
}

async fn install_aoa_udev_rule() -> Result<()> {
    let target = "/etc/udev/rules.d/99-pocketbridge-aoa.rules";
    let content = read_udev_rule_contents();

    if std::fs::write(target, &content).is_ok() {
        let _ = tokio::process::Command::new("udevadm")
            .args(["control", "--reload-rules"])
            .status()
            .await;
        let _ = tokio::process::Command::new("udevadm")
            .args(["trigger"])
            .status()
            .await;
        return Ok(());
    }

    // Try sudo tee when non-root
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("sudo")
        .args(["tee", target])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .spawn()
        .context("Failed to spawn sudo tee for udev rule installation")?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(content.as_bytes()).await?;
    }
    let status = child.wait().await?;
    if !status.success() {
        anyhow::bail!(
            "Failed to install udev rule to {target} (exit code: {:?})",
            status.code()
        );
    }

    let _ = tokio::process::Command::new("sudo")
        .args(["udevadm", "control", "--reload-rules"])
        .status()
        .await;
    let _ = tokio::process::Command::new("sudo")
        .args(["udevadm", "trigger"])
        .status()
        .await;
    Ok(())
}
