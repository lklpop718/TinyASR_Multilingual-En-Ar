use crate::storage::history::SessionDetail;

pub fn export_txt(detail: &SessionDetail) -> String {
    let mut out = format!("# {}\n# Created: {}\n\n", detail.session.title, detail.session.created_at);
    for m in &detail.messages {
        out.push_str(&format!("[{} | {} | {}]\n{}\n\n", m.created_at, m.source, m.lang.to_uppercase(), m.text));
    }
    out
}

pub fn export_jsonl(detail: &SessionDetail) -> anyhow::Result<String> {
    let mut lines = Vec::with_capacity(detail.messages.len());
    for m in &detail.messages {
        lines.push(serde_json::to_string(m)?);
    }
    Ok(lines.join("\n"))
}
