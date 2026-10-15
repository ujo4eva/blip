use std::{env, fs, path::PathBuf, process::Command};

use anyhow::{anyhow, Context, Result};
use futures::{channel::oneshot, future};
use presage::libsignal_service::configuration::SignalServers;
use presage::model::identity::OnNewIdentity;
use presage::Manager;
use presage_store_sqlite::SqliteStore;

fn data_dir() -> PathBuf {
    let home = env::var("HOME").expect("HOME not set");
    PathBuf::from(home).join(".local/share/blip")
}

#[tokio::main]
async fn main() -> Result<()> {
    let dir = data_dir();
    fs::create_dir_all(&dir).context("failed to create data dir")?;
    let db = dir.join("store.db3");
    let db_arg = db.to_string_lossy().into_owned();
    let passphrase = env::var("BLIP_PASSPHRASE").ok();

    let store =
        SqliteStore::open_with_passphrase(&db_arg, passphrase.as_deref(), OnNewIdentity::Trust)
            .await
            .context("failed to open store")?;

    println!("starting device provisioning...");

    let (provisioning_tx, provisioning_rx) = oneshot::channel();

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
                    let svg_path = data_dir().join("link-qr.svg");
                    let code =
                        qrcode::QrCode::new(text.as_bytes()).context("failed to encode QR")?;
                    let svg = code
                        .render::<qrcode::render::svg::Color>()
                        .min_dimensions(520, 520)
                        .build();
                    fs::write(&svg_path, svg).context("failed to write QR svg")?;

                    println!();
                    println!("To link blip:");
                    println!("  1. open Signal on your phone");
                    println!("  2. Settings > Linked devices > Link a device");
                    println!("  3. scan this QR code");
                    println!();
                    println!("  QR image: {}", svg_path.display());
                    println!("  raw URL:  {text}");
                    println!();

                    let _ = Command::new("xdg-open").arg(&svg_path).spawn();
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
