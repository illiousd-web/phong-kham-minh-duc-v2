//! Only passive, single-revision PDFs; parse all indirect objects (including
//! compressed ones), not a byte-search for JavaScript or a trusted /Count.
use super::{Error, ImagingAttachment, Result, STANDARD};
use base64::Engine as _;
use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use store::clinic::imaging::ecg::Pdf;

const MAX: usize = 5 * 1024 * 1024;
pub(super) const BODY_MAX: usize = MAX.div_ceil(3) * 4 + 4096;
const INVALID: &str = "ECG_INVALID_PDF";
const UNSAFE: &str = "ECG_UNSAFE_PDF";

// Deny actions, scripts, forms, attachments, external content and rich media,
// including actions attached to annotations or buried inside object streams.
fn unsafe_name(name: &[u8]) -> bool {
    matches!(
        name,
        b"Encrypt"
            | b"Crypt"
            | b"JavaScript"
            | b"JS"
            | b"OpenAction"
            | b"AA"
            | b"Action"
            | b"Launch"
            | b"GoTo"
            | b"GoToE"
            | b"GoToR"
            | b"Named"
            | b"URI"
            | b"SubmitForm"
            | b"ImportData"
            | b"ResetForm"
            | b"Hide"
            | b"SetOCGState"
            | b"Trans"
            | b"Thread"
            | b"GoTo3DView"
            | b"Rendition"
            | b"RichMediaExecute"
            | b"Sound"
            | b"Movie"
            | b"RichMedia"
            | b"Screen"
            | b"3D"
            | b"XFA"
            | b"AcroForm"
            | b"EmbeddedFile"
            | b"EmbeddedFiles"
            | b"Filespec"
            | b"FileAttachment"
            | b"EF"
            | b"AF"
            | b"XRefStm"
            | b"Prev"
    )
}

fn passive_dict(d: &Dictionary, depth: usize) -> bool {
    d.iter()
        .all(|(key, obj)| !unsafe_name(key) && key != b"A" && passive(obj, depth + 1))
}

fn passive(obj: &Object, depth: usize) -> bool {
    if depth > 64 {
        return false;
    }
    match obj {
        Object::Name(name) => !unsafe_name(name),
        Object::Stream(stream) => !stream.dict.has(b"F") && passive_dict(&stream.dict, depth),
        Object::Dictionary(d) => passive_dict(d, depth),
        Object::Array(items) => items.iter().all(|child| passive(child, depth + 1)),
        _ => true,
    }
}

type Checked<T> = std::result::Result<T, &'static str>;
fn pages(
    doc: &Document,
    id: ObjectId,
    parent: Option<ObjectId>,
    depth: usize,
    seen: &mut HashSet<ObjectId>,
) -> Checked<i32> {
    if depth > 24 || !seen.insert(id) {
        return Err(INVALID);
    }
    let d = doc
        .objects
        .get(&id)
        .and_then(|o| o.as_dict().ok())
        .ok_or(INVALID)?;
    if let Some(parent) = parent {
        if d.get(b"Parent").and_then(Object::as_reference).ok() != Some(parent) {
            return Err(INVALID);
        }
        if d.has_type(b"Page") && !d.has(b"Kids") {
            return Ok(1);
        }
    }
    if !d.has_type(b"Pages") {
        return Err(INVALID);
    }
    let children = d
        .get(b"Kids")
        .and_then(Object::as_array)
        .map_err(|_| INVALID)?;
    let declared = d
        .get(b"Count")
        .and_then(Object::as_i64)
        .map_err(|_| INVALID)?;
    if declared > 20 || children.len() > 20 {
        return Err("ECG_PAGE_LIMIT");
    }
    if children.is_empty() {
        return Err(INVALID);
    }
    let mut total = 0;
    for child in children {
        total += pages(
            doc,
            child.as_reference().map_err(|_| INVALID)?,
            Some(id),
            depth + 1,
            seen,
        )?;
        if total > 20 {
            return Err("ECG_PAGE_LIMIT");
        }
    }
    if i64::from(total) != declared {
        return Err(INVALID);
    }
    Ok(total)
}

fn inspect(bytes: &[u8]) -> Checked<i32> {
    if bytes.len() > MAX {
        return Err("ECG_SIZE_LIMIT");
    }
    let bytes = bytes.trim_ascii_end();
    if !bytes.starts_with(b"%PDF-")
        || !bytes.ends_with(b"%%EOF")
        || bytes.windows(5).filter(|s| *s == b"%%EOF").count() != 1
    {
        return Err(INVALID);
    }
    let options = LoadOptions {
        strict: true,
        max_decompressed_size: Some(8 * 1024 * 1024),
        ..Default::default()
    };
    let doc = Document::load_mem_with_options(bytes, options).map_err(|_| INVALID)?;
    if doc.is_encrypted()
        || doc.was_encrypted()
        || !passive_dict(&doc.trailer, 0)
        || !doc.objects.values().all(|o| passive(o, 0))
    {
        return Err(UNSAFE);
    }
    let root = doc.catalog().map_err(|_| INVALID)?;
    if !root.has_type(b"Catalog") {
        return Err(INVALID);
    }
    let tree = root
        .get(b"Pages")
        .and_then(Object::as_reference)
        .map_err(|_| INVALID)?;
    pages(&doc, tree, None, 0, &mut HashSet::new())
}

pub(super) async fn prepare(p: ImagingAttachment) -> Result<Pdf> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    if p.data_base64.len() > MAX.div_ceil(3) * 4 {
        return Err(Error::Imaging("ECG_SIZE_LIMIT"));
    }
    let file_name = p.file_name.ok_or(Error::Field("file_name"))?;
    if file_name.trim() != file_name
        || file_name.chars().count() > 255
        || file_name.chars().any(char::is_control)
        || file_name.contains(['/', '\\', ':'])
        || !file_name
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.trim().is_empty() && ext.eq_ignore_ascii_case("pdf"))
        || p.declared_mime.is_some_and(|s| s != "application/pdf")
    {
        return Err(Error::Imaging(INVALID));
    }
    let slot = SLOTS
        .try_acquire()
        .map_err(|_| Error::Imaging("IMAGING_BUSY"))?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let bytes = STANDARD
            .decode(&p.data_base64)
            .map_err(|_| Error::Imaging(INVALID))?;
        let pages = inspect(&bytes).map_err(Error::Imaging)?;
        Ok(Pdf {
            order_id: p.order_id,
            file_name,
            byte_size: bytes.len() as i32,
            pages,
            sha256: hex::encode(Sha256::digest(&bytes)),
            data_base64: p.data_base64,
        })
    })
    .await
    .map_err(|_| Error::Imaging(INVALID))?
}
