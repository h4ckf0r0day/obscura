use obscura_dom::{extract_document, ExtractionPolicy, OutputFormat};
use serde_json::{json, Value};

use crate::dispatch::CdpContext;

pub async fn handle(
    method: &str,
    _params: &Value,
    ctx: &mut CdpContext,
    session_id: &Option<String>,
) -> Result<Value, String> {
    match method {
        "getMarkdown" => {
            let page = ctx.get_session_page_mut(session_id).ok_or("No page")?;
            let markdown = page
                .with_dom(|dom| {
                    extract_document(dom, OutputFormat::Markdown, ExtractionPolicy::FullDocument)
                })
                .unwrap_or_default();
            Ok(json!({ "markdown": markdown }))
        }
        _ => Err(format!("Unknown LP method: {}", method)),
    }
}
