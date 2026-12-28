use std::env;

use anyhow::{anyhow, Context, Result};
use blip_core::core::{data_dir, ensure_private_dir, restrict_private_file};
use futures::{pin_mut, StreamExt};
use presage::libsignal_service::content::ContentBody;
use presage::model::identity::OnNewIdentity;
use presage::model::messages::Received;
use presage::Manager;
use presage_store_sqlite::SqliteStore;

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
    let mut manager = Manager::load_registered(store)
        .await
        .map_err(|e| anyhow!("not linked yet - run the link example first: {e:?}"))?;

    let local = tokio::task::LocalSet::new();
    local
        .run_until(async {
            let messages = manager
                .receive_messages()
                .await
                .map_err(|e| anyhow!("failed to open message stream: {e:?}"))?;
            pin_mut!(messages);

            let mut seen = 0;
            while let Some(received) = messages.next().await {
                match received {
                    Received::QueueEmpty => {
                        println!("[sync] queue drained");
                    }
                    Received::Contacts => println!("[sync] contacts"),
                    Received::Content(content) => {
                        let sender = format!("{:?}", content.metadata.sender);
                        match &content.body {
                            ContentBody::DataMessage(data) => {
                                let text = data.body.as_deref().unwrap_or("(non-text)");
                                let ts = data.timestamp.unwrap_or_default();
                                println!("[{ts}] {sender}: {text}");
                            }
                            other => println!("[event] {sender}: {other:?}"),
                        }
                        seen += 1;
                    }
                    Received::DecryptionError(err) => {
                        println!("[error] decryption failed: {err:?}")
                    }
                }
            }

            println!("received {seen} content messages");
            Ok(())
        })
        .await
}
