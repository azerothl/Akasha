//! Validate uploaded chat sources before dispatch. Upload names are labels, never paths.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;

const MAX_FILES: usize = 8;
const MAX_UPLOAD_BYTES: usize = 24 * 1024 * 1024;
const MAX_TEXT_BYTES: usize = 64 * 1024;
pub(crate) const MAX_CACHED_SESSIONS: usize = 32;

#[derive(Clone, Debug)]
pub(crate) struct ChatDocument {
    name: String,
    text: String,
}

#[derive(Default, Debug)]
pub(crate) struct ChatAttachments {
    pub images: Vec<String>,
    pub documents: Vec<ChatDocument>,
}

#[derive(Debug)]
pub(crate) struct AttachmentError {
    pub code: &'static str,
    pub detail: String,
}

fn error(name: &str, code: &'static str, fr: &str, en: &str) -> AttachmentError {
    let message = if crate::pdf_extract_safe::daemon_locale_is_en() {
        en
    } else {
        fr
    };
    let detail = if name.is_empty() {
        message.to_owned()
    } else {
        format!("{name}: {message}")
    };
    AttachmentError { code, detail }
}

impl AttachmentError {
    pub fn immediate_only() -> Self {
        error(
            "",
            "chat_attachment_immediate_only",
            "Pour envoyer un fichier, choisissez l’envoi immédiat.",
            "Choose immediate delivery to send an attachment.",
        )
    }

    pub fn missing() -> Self {
        error("", "missing_chat_attachment",
            "Aucune pièce jointe correspondante dans cette discussion. Joignez de nouveau le document.",
            "No matching attachment in this conversation. Attach the document again.")
    }
}

fn label(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '«' | '»' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(140)
        .collect()
}

fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

pub(crate) fn parse(value: Option<&Value>) -> Result<ChatAttachments, AttachmentError> {
    let Some(value) = value else {
        return Ok(ChatAttachments::default());
    };
    let files = value.as_array().ok_or_else(|| {
        error(
            "",
            "invalid_chat_attachment",
            "Liste de pièces jointes invalide.",
            "Invalid attachment list.",
        )
    })?;
    if files.len() > MAX_FILES {
        return Err(error(
            "",
            "attachment_too_large",
            "8 pièces jointes au maximum.",
            "Up to 8 attachments are allowed.",
        ));
    }
    let mut result = ChatAttachments::default();
    let mut uploaded = 0;
    let mut text_bytes = 0;
    for file in files {
        let field = |key| file.get(key).and_then(Value::as_str).unwrap_or_default();
        let name = label(field("name"));
        let name = if name.is_empty() {
            "file".to_owned()
        } else {
            name
        };
        let mime = field("mime_type")
            .split(';')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let ext = extension(&name);
        let image = mime.starts_with("image/") || field("type") == "image";
        let generic = mime.is_empty() || mime == "application/octet-stream";
        let pdf = mime == "application/pdf" || (generic && ext == "pdf");
        let text = mime.starts_with("text/")
            || mime == "application/csv"
            || (generic && matches!(ext.as_str(), "txt" | "md" | "csv"));
        let unreadable = || {
            error(
                &name,
                "invalid_chat_attachment",
                "Fichier vide ou illisible.",
                "File is empty or unreadable.",
            )
        };
        let too_large = || {
            error(
                &name,
                "attachment_too_large",
                "Limite dépassée (24 Mio de fichiers et 64 Kio de texte extrait par envoi).",
                "Limit exceeded (24 MiB of files and 64 KiB of extracted text per message).",
            )
        };
        if !image && !pdf && !text {
            return Err(error(&name, "invalid_chat_attachment",
                "Format non pris en charge. Utilisez du texte UTF-8 ou un PDF avec texte sélectionnable.",
                "Unsupported format. Use UTF-8 text or a PDF with selectable text."));
        }
        let encoded = field("content_base64");
        if encoded.len() > (MAX_UPLOAD_BYTES - uploaded).div_ceil(3) * 4 {
            return Err(too_large());
        }
        let bytes = STANDARD.decode(encoded).map_err(|_| unreadable())?;
        if bytes.is_empty() {
            return Err(unreadable());
        }
        uploaded += bytes.len();
        if uploaded > MAX_UPLOAD_BYTES {
            return Err(too_large());
        }
        if image {
            let mime = match mime.as_str() {
                x if x.starts_with("image/")
                    && x.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/+.-".contains(&b)) =>
                {
                    x
                }
                "" | "application/octet-stream" if field("type") == "image" => "image/png",
                _ => return Err(unreadable()),
            };
            result.images.push(format!("data:{mime};base64,{encoded}"));
            continue;
        }
        let text = if pdf {
            crate::pdf_extract_safe::extract_text_from_mem(&bytes).map_err(|failure| {
                AttachmentError {
                    code: "invalid_chat_attachment",
                    detail: format!(
                        "{name}: {}",
                        crate::pdf_extract_safe::pdf_extract_user_message(
                            failure,
                            crate::pdf_extract_safe::daemon_locale_is_en()
                        )
                    ),
                }
            })?
        } else {
            if bytes.len() > MAX_TEXT_BYTES - text_bytes {
                return Err(too_large());
            }
            String::from_utf8(bytes).map_err(|_| unreadable())?
        };
        let text = text.trim_start_matches('\u{feff}').trim();
        if text.is_empty() || text.contains('\0') {
            return Err(unreadable());
        }
        text_bytes += text.len();
        if text_bytes > MAX_TEXT_BYTES {
            return Err(too_large());
        }
        result.documents.push(ChatDocument {
            name,
            text: text.to_owned(),
        });
    }
    Ok(result)
}

pub(crate) fn context(documents: &[ChatDocument]) -> String {
    documents
        .iter()
        .map(|doc| format!("[Document « {} »]\n{}", doc.name, doc.text))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Explicit references only: an ordinary turn must not implicitly export an old upload.
pub(crate) fn references_upload(request: &str) -> bool {
    let request = request.to_lowercase();
    [
        "la pièce jointe",
        "les pièces jointes",
        "cette pièce jointe",
        "le document joint",
        "du document joint",
        "les documents joints",
        "le fichier joint",
        "les fichiers joints",
        "du fichier joint",
        "the attachment",
        "the attached document",
        "the attached file",
        "the uploaded document",
        "the uploaded file",
    ]
    .iter()
    .any(|cue| request.contains(cue))
}

pub(crate) fn relevant(request: &str, documents: &[ChatDocument]) -> Vec<ChatDocument> {
    static FILE_NAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)[\p{L}\p{N}_-][\p{L}\p{N}_.-]*\.(txt|md|csv|pdf|docx)\b")
            .expect("static document reference pattern")
    });
    let request = request.to_lowercase();
    // Prefer a complete matching label, including names with spaces. If another
    // file is explicitly named, don't fall back to a differently named upload.
    let is_name_char = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-');
    let matched = documents
        .iter()
        .filter(|doc| {
            let name = doc.name.to_lowercase();
            request.match_indices(&name).any(|(start, _)| {
                let tail = &request[start + name.len()..];
                let has_prefix = request[..start]
                    .chars()
                    .next_back()
                    .is_some_and(is_name_char)
                    || request[..start].ends_with('.');
                let has_suffix = tail.chars().next().is_some_and(is_name_char)
                    || tail
                        .strip_prefix('.')
                        .is_some_and(|s| s.starts_with(is_name_char));
                !has_prefix && !has_suffix
            })
        })
        .cloned()
        .collect::<Vec<_>>();
    if !matched.is_empty() {
        return matched;
    }
    let refers_to_current = ["ce document", "ce fichier", "this document", "this file"]
        .iter()
        .any(|cue| request.contains(cue));
    if (references_upload(&request) || refers_to_current) && !FILE_NAME.is_match(&request) {
        documents.to_vec()
    } else {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(name: &str, mime: &str, bytes: &[u8]) -> Value {
        json!({"type": "document", "name": name, "mime_type": mime, "content_base64": STANDARD.encode(bytes)})
    }

    fn pdf_with_text(value: &str) -> Vec<u8> {
        let mut pdf = String::from("%PDF-1.4\n");
        let stream = format!("BT /F1 14 Tf 50 700 Td ({value}) Tj ET\n");
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>".to_owned(),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
            format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()),
        ];
        let mut offsets = Vec::new();
        for (i, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf.push_str(&format!("{} 0 obj\n{object}\nendobj\n", i + 1));
        }
        let xref = pdf.len();
        pdf.push_str("xref\n0 6\n0000000000 65535 f \n");
        for offset in offsets {
            pdf.push_str(&format!("{offset:010} 00000 n \n"));
        }
        pdf.push_str(&format!(
            "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        ));
        pdf.into_bytes()
    }

    #[test]
    fn txt_and_generic_pdf_contribute_actual_text() {
        let pdf = pdf_with_text("GIVRE-PDF-3574");
        let parsed = parse(Some(&json!([
            file(
                "témoin.txt",
                "text/plain;charset=utf-8",
                "\u{feff}La référence est NEIGE-TXT-1829.".as_bytes()
            ),
            file("bon.PDF", "application/octet-stream", &pdf)
        ])))
        .unwrap();
        let source = context(&parsed.documents);
        assert!(source.contains("NEIGE-TXT-1829"));
        assert!(source.contains("GIVRE-PDF-3574"));
        assert!(!source.contains("%PDF-1.4"));
        assert!(parsed.images.is_empty());
        assert!(context(&parse(None).unwrap().documents).is_empty());
        assert!(relevant("Résume le document joint inconnu.pdf", &parsed.documents).is_empty());
        assert!(relevant("Titre du document joint charbon.PDF ?", &parsed.documents).is_empty());
        assert!(relevant("Donne-moi la météo", &parsed.documents).is_empty());
        let chosen = context(&relevant("Résume témoin.txt", &parsed.documents));
        assert!(chosen.contains("NEIGE-TXT-1829"));
        assert!(!chosen.contains("GIVRE-PDF-3574"));
    }

    #[test]
    fn invalid_files_never_report_success() {
        for bad in [
            file(
                "test.docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                b"no",
            ),
            file("empty.txt", "text/plain", b" \n"),
            file("binary.txt", "application/octet-stream", b"\x00\xff"),
            file("broken.pdf", "application/pdf", b"%PDF-1.4"),
            file("scan.pdf", "application/pdf", &pdf_with_text("")),
            json!({"name":"bad.txt", "mime_type":"text/plain", "content_base64":"###"}),
        ] {
            assert_eq!(
                parse(Some(&json!([bad]))).unwrap_err().code,
                "invalid_chat_attachment"
            );
        }
        let large = file("big.txt", "text/plain", &vec![b'x'; MAX_TEXT_BYTES + 1]);
        assert_eq!(
            parse(Some(&json!([large]))).unwrap_err().code,
            "attachment_too_large"
        );
    }
}
