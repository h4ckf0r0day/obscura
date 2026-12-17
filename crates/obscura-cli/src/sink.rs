use anyhow::Result;
use serde::Serialize;
use std::path::PathBuf;
use tokio::fs::OpenOptions;
use tokio::io::{AsyncWriteExt, BufWriter};
use tokio::sync::mpsc;

#[derive(Debug, Serialize)]
pub struct ScrapeRecord {
    pub url: String,
    pub status: Option<u16>,
    pub ok: bool,
    pub data: serde_json::Value,
    pub error: Option<String>,
    pub elapsed_ms: u64,
}

pub enum SinkTarget {
    Stdout,
    NdjsonFile(PathBuf),
}

pub struct StreamingSink {
    tx: mpsc::Sender<ScrapeRecord>,
    handle: tokio::task::JoinHandle<Result<()>>,
}

impl StreamingSink {
    pub async fn new(target: SinkTarget, buffer_size: usize) -> Result<Self> {
        let (tx, mut rx) = mpsc::channel::<ScrapeRecord>(buffer_size);

        let handle = tokio::spawn(async move {
            match target {
                SinkTarget::Stdout => {
                    let mut out = BufWriter::new(tokio::io::stdout());
                    while let Some(record) = rx.recv().await {
                        let line = serde_json::to_string(&record)?;
                        out.write_all(line.as_bytes()).await?;
                        out.write_all(b"\n").await?;
                        out.flush().await?;
                    }
                }
                SinkTarget::NdjsonFile(path) => {
                    let file = OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .await?;
                    let mut writer = BufWriter::new(file);
                    while let Some(record) = rx.recv().await {
                        let line = serde_json::to_string(&record)?;
                        writer.write_all(line.as_bytes()).await?;
                        writer.write_all(b"\n").await?;
                        writer.flush().await?;
                    }
                }
            }
            Ok(())
        });

        Ok(Self { tx, handle })
    }

    pub async fn send(&self, record: ScrapeRecord) -> Result<()> {
        self.tx
            .send(record)
            .await
            .map_err(|_| anyhow::anyhow!("Streaming sink channel closed"))
    }

    /// Close channel and wait for all buffered records to flush to disk
    pub async fn finish(self) -> Result<()> {
        drop(self.tx);
        self.handle.await??;
        Ok(())
    }
}
