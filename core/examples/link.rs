use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

use anyhow::{anyhow, Context, Result};
use blip_core::core::{data_dir, ensure_private_dir, restrict_private_file};
use futures::{channel::oneshot, future};
use presage::libsignal_service::configuration::SignalServers;
use presage::model::identity::OnNewIdentity;
use presage::Manager;
use presage_store_sqlite::SqliteStore;

/// Removes the temporary provisioning QR SVG when the linking flow exits
/// (whether it succeeds, fails, or returns early).
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_private_svg(path: &Path, svg: &str) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).context("failed to create QR svg")?;
    file.write_all(svg.as_bytes())
        .context("failed to write QR svg")?;
    restrict_private_file(path).context("failed to harden QR svg permissions")?;
    Ok(())
}

fn open_file(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(path)
        .spawn();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

#[tokio::main]
async fn main() -> Result<()> {
    let dir = data_dir().map_err(|e| anyhow!(e))?;
    ensure_private_dir(&dir).context("failed to create data dir")?;
    let db = dir.join("store.db3");
    let db_arg = db.to_string_lossy().into_owned();
    let passphrase = env::var("BLIP_PASSPHRASE").ok();

    let store =
        SqliteStore::open_with_passphrase(&db_arg, passphrase.as_deref(), OnNewIdentity::Trust)
            .await
            .context("failed to open store")?;
    if db.exists() {
        let _ = restrict_private_file(&db);
    }

    println!("starting device provisioning...");

    let (provisioning_tx, provisioning_rx) = oneshot::channel();
    let svg_path = dir.join("link-qr.svg");
    let _qr_cleanup = RemoveOnDrop(svg_path.clone());

    let local = tokio::task::LocalSet::new();
    let result = local
        .run_until(async {
            let (link_result, qr_result) = future::join(
                Manager::link_secondary_device(
                    store,
                    SignalServers::Production,
                    "blip".to_string(),
                    provisioning_tx,
                ),
                async move {
                    let url = provisioning_rx
                        .await
                        .map_err(|e| anyhow!("provisioning link cancelled: {e}"))?;
                    let text = url.to_string();
                    let code =
                        qrcode::QrCode::new(text.as_bytes()).context("failed to encode QR")?;
                    let svg = code
                        .render::<qrcode::render::svg::Color>()
                        .min_dimensions(520, 520)
                        .build();
                    write_private_svg(&svg_path, &svg)?;

                    println!();
                    println!("To link blip:");
                    println!("  1. open Signal on your phone");
                    println!("  2. Settings > Linked devices > Link a device");
                    println!(
                        "  3. scan this QR code (removed automatically when linking finishes)"
                    );
                    println!();
                    println!("  QR image: {}", svg_path.display());
                    println!("  raw URL:  {text}");
                    println!();

                    open_file(&svg_path);
                    Ok::<_, anyhow::Error>(())
                },
            )
            .await;
            qr_result?;
            let manager = link_result.map_err(|e| anyhow!("linking failed: {e:?}"))?;
            Ok::<_, anyhow::Error>(manager)
        })
        .await?;

    println!("linked as a secondary device");
    let whoami = result
        .whoami()
        .await
        .map_err(|e| anyhow!("whoami: {e:?}"))?;
    println!("whoami: {whoami:?}");
    println!("store: {}", db.display());
    Ok(())
}
