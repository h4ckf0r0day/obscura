
use std::sync::Arc;

use obscura_browser::{BrowserContext, Page, WaitUntil};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Deserialize)]
#[serde(tag = "cmd")]
enum WorkerCommand {
    #[serde(rename = "navigate")]
    Navigate {
        url: String,
        #[serde(default, rename = "waitUntil")]
        wait_until: NavigationWaitUntil,
    },
    #[serde(rename = "evaluate")]
    Evaluate { expression: String },
    #[serde(rename = "title")]
    Title,
    #[serde(rename = "dump_html")]
    DumpHtml,
    #[serde(rename = "dump_text")]
    DumpText,
    #[serde(rename = "shutdown")]
    Shutdown,
}

/// Keep the wire protocol strict: WaitUntil::from_str falls back to Load.
#[derive(Debug, Default, Deserialize)]
enum NavigationWaitUntil {
    #[default]
    #[serde(rename = "load")]
    Load,
    #[serde(rename = "domcontentloaded")]
    DomContentLoaded,
    #[serde(rename = "networkidle0")]
    NetworkIdle0,
    #[serde(rename = "networkidle2")]
    NetworkIdle2,
}

impl From<NavigationWaitUntil> for WaitUntil {
    fn from(value: NavigationWaitUntil) -> Self {
        match value {
            NavigationWaitUntil::Load => Self::Load,
            NavigationWaitUntil::DomContentLoaded => Self::DomContentLoaded,
            NavigationWaitUntil::NetworkIdle0 => Self::NetworkIdle0,
            NavigationWaitUntil::NetworkIdle2 => Self::NetworkIdle2,
        }
    }
}

#[derive(Debug, Serialize)]
struct WorkerResponse {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

impl WorkerResponse {
    fn success(result: serde_json::Value) -> Self {
        WorkerResponse { ok: true, result: Some(result), error: None }
    }
    fn error(msg: String) -> Self {
        WorkerResponse { ok: false, result: None, error: Some(msg) }
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter("warn")
        .with_writer(std::io::stderr)
        .init();

    let proxy = match std::env::var("OBSCURA_PROXY") {
        Ok(proxy) => Some(proxy).filter(|s| !s.is_empty()),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            eprintln!("Invalid OBSCURA_PROXY: expected UTF-8");
            std::process::exit(1);
        }
    };
    if let Some(ref proxy_url) = proxy {
        if let Err(err) = obscura_net::validate_proxy_url(proxy_url) {
            eprintln!("Invalid OBSCURA_PROXY: {err}");
            std::process::exit(1);
        }
    }
    let stealth = std::env::var("OBSCURA_STEALTH")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    let obey_robots = std::env::var("OBSCURA_OBEY_ROBOTS")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes" | "on"))
        .unwrap_or(false);
    // Empty or unset means the Windows default; anything else must parse, the
    // same as `--platform` on the parent, so a typo never silently changes
    // the identity.
    let stealth_platform = match std::env::var("OBSCURA_STEALTH_PLATFORM") {
        Ok(v) if !v.trim().is_empty() => match v.trim().parse::<obscura_net::StealthPlatform>() {
            Ok(platform) => platform,
            Err(e) => {
                eprintln!("Error: invalid OBSCURA_STEALTH_PLATFORM value: {e}");
                std::process::exit(1);
            }
        },
        _ => obscura_net::StealthPlatform::default(),
    };
    let user_agent = std::env::var("OBSCURA_USER_AGENT")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let mut context =
        BrowserContext::with_full_options("worker".to_string(), proxy, stealth, user_agent);
    context.obey_robots = obey_robots;
    context.stealth_platform = stealth_platform;
    let context = Arc::new(context);
    let mut page = Page::new("page-1".to_string(), context);

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin);
    let mut line = String::new();

    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("Worker stdin error: {}", e);
                break;
            }
        }

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let cmd: WorkerCommand = match serde_json::from_str(trimmed) {
            Ok(c) => c,
            Err(e) => {
                let resp = WorkerResponse::error(format!("Invalid command: {}", e));
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                let _ = stdout.write_all(out.as_bytes()).await;
                let _ = stdout.flush().await;
                continue;
            }
        };

        let resp = match cmd {
            WorkerCommand::Navigate { url, wait_until } => {
                match page.navigate_with_wait(&url, wait_until.into()).await {
                    Ok(()) => {
                        // Navigation clears the event list and records the main
                        // Document response before scripts and child frames.
                        // Its status is the final response after HTTP redirects.
                        // Zero denotes a blocked request, not an HTTP response.
                        let status = page.network_events.iter()
                            .find(|event| event.resource_type == "Document")
                            .filter(|event| {
                                event.status != 0
                                    && (event.url.starts_with("http://") || event.url.starts_with("https://"))
                            })
                            .map(|event| event.status);
                        WorkerResponse::success(serde_json::json!({
                            "title": page.title,
                            "url": page.url_string(),
                            "status": status,
                        }))
                    },
                    Err(e) => WorkerResponse::error(e.to_string()),
                }
            }
            WorkerCommand::Evaluate { expression } => {
                // Await promise-returning expressions so async IIFEs resolve
                // before serialization. Previously the sync path serialized an
                // unresolved Promise as `{}`, making single-invocation flows
                // that call async app APIs impossible (issue #693). A 30s cap
                // matches the CDP await timeout so a never-settling promise
                // cannot hang the worker.
                let result = match page
                    .evaluate_for_cdp_with_timeout(&expression, true, true, 30_000)
                    .await
                {
                    Ok(info) => match info.value {
                        Some(v) => v,
                        None => serde_json::Value::String(info.description),
                    },
                    Err(_) => serde_json::Value::Null,
                };
                WorkerResponse::success(result)
            }
            WorkerCommand::Title => {
                WorkerResponse::success(serde_json::json!(page.title))
            }
            WorkerCommand::DumpHtml => {
                let html = page.with_dom(|dom| {
                    if let Ok(Some(html_node)) = dom.query_selector("html") {
                        dom.outer_html(html_node)
                    } else {
                        dom.inner_html(dom.document())
                    }
                }).unwrap_or_default();
                WorkerResponse::success(serde_json::json!(html))
            }
            WorkerCommand::DumpText => {
                let text = page.with_dom(|dom| {
                    if let Ok(Some(body)) = dom.query_selector("body") {
                        dom.text_content(body)
                    } else {
                        String::new()
                    }
                }).unwrap_or_default();
                WorkerResponse::success(serde_json::json!(text))
            }
            WorkerCommand::Shutdown => {
                let resp = WorkerResponse::success(serde_json::json!("bye"));
                let mut out = serde_json::to_string(&resp).unwrap();
                out.push('\n');
                let _ = stdout.write_all(out.as_bytes()).await;
                let _ = stdout.flush().await;
                break;
            }
        };

        let mut out = serde_json::to_string(&resp).unwrap();
        out.push('\n');
        let _ = stdout.write_all(out.as_bytes()).await;
        let _ = stdout.flush().await;
    }
}
