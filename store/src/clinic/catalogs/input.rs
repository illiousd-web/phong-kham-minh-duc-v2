//! The only supported wire format for local imports is a bounded,
//! headered UTF-8 CSV. Report field/line positions, never source values.
use super::*;
use csv::StringRecord;

pub const BARE_CR_MESSAGE: &str = "CSV có CR đơn; dùng LF hoặc CRLF, kể cả trong ô có ngoặc kép.";

/// One-based physical line of the first CR not followed immediately by LF.
/// Scan raw bytes before CSV parsing or trimming can change record boundaries.
pub fn bare_cr_line(bytes: &[u8]) -> Option<usize> {
    let mut line = 1;
    for (offset, &b) in bytes.iter().enumerate() {
        match b {
            b'\r' if bytes.get(offset + 1) != Some(&b'\n') => return Some(line),
            b'\n' => line += 1,
            _ => {}
        }
    }
    None
}

pub(super) fn bare_cr_issue(bytes: &[u8]) -> Option<Value> {
    bare_cr_line(bytes).map(|line| json!({"line":line,"field":"bare_cr","reason":BARE_CR_MESSAGE}))
}

pub const MAX_BYTES: u64 = 12 * 1024 * 1024;
const ETHNIC: &str = "Mã dân tộc,Tên dân tộc,Tên gọi khác";
const GEO: &str = "Mã tỉnh (BNV),Tên tỉnh/TP mới,Mã phường/xã mới,Tên Phường/Xã mới,Tên Quận huyện TMS (cũ),Nguồn mã xã,Mã ĐVHC chính thức";
const CV1027: &str = "stt,ma_xa,ten_xa,ten_tinh";
const CLS: &str = "nhom,stt_trong_phu_luc,ma_dung_chung,ten,ma_kt_tt23,ten_kt_tt23,ma_loinc,ten_loinc,thanh_phan,thuoc_tinh,thoi_gian,he_mau,phuong_phap,don_vi";
const PL01: &str = "stt,ma_ky_thuat,ten_chuong,ten_ky_thuat";
const PL02: &str = "stt,stt_trong_chuong,ten_chuong,ma_lien_ket_pl01,ten_ky_thuat";
const JOB: &str = "code,name";

type Parents = HashMap<String, Vec<(String, String)>>;

#[derive(Default)]
pub(super) struct Parsed {
    pub(super) rows: BTreeMap<&'static str, Vec<Item>>,
    pub(super) errors: usize,
    pub(super) issues: Vec<Value>,
}
impl Parsed {
    fn error(&mut self, line: usize, field: &'static str) {
        self.errors += 1;
        if self.issues.len() < 30 {
            self.issues.push(json!({"line":line,"field":field}));
        }
    }
}

pub(super) fn valid_text(s: &str, max: usize) -> bool {
    !clean(s).is_empty() && s.chars().count() <= max && !s.chars().any(char::is_control)
}

// The CSV crate accepts some malformed quotes by default. As with K8,
// enforce one physical record per line and doubled embedded quote marks.
pub(crate) fn well_quoted(line: &str) -> bool {
    let mut quoted = false;
    let mut boundary = true;
    let mut closed = false;
    for ch in line.chars() {
        match ch {
            '"' if quoted => {
                quoted = false;
                closed = true;
            }
            '"' if boundary || closed => {
                quoted = true;
                boundary = false;
                closed = false;
            }
            ',' if !quoted => {
                boundary = true;
                closed = false;
            }
            '"' => return false,
            _ if closed || ch.is_control() => return false,
            _ => boundary = false,
        }
    }
    !quoted && !line.is_empty()
}

fn header(command: &str, h: &str) -> bool {
    match command {
        "import-dvhc" => matches!(h, GEO | CV1027),
        "import-ethnic" => h == ETHNIC,
        "import-occupation" => h == JOB,
        "import-tt23" => matches!(h, PL01 | PL02),
        "import-qd1227" => h == CLS,
        _ => false,
    }
}

type InputRow = (&'static str, Item, Option<(String, String)>);
fn item(
    h: &str,
    row: &StringRecord,
    parents: &Parents,
) -> std::result::Result<InputRow, &'static str> {
    let mut x = Item::default();
    let mut parent = None;
    let (kind, code, name) = match h {
        GEO | CV1027 => {
            let (province, province_name, code, name) = if h == GEO {
                if !digits(&row[0], 2) || !valid_text(&row[1], 300) {
                    return Err("parent_code");
                }
                // Source TMS codes are never promoted to official commune IDs.
                if !row[2].is_empty() && !row[2].bytes().all(|c| c.is_ascii_digit()) {
                    return Err("tms_code");
                }
                x.details.insert("tms_code".into(), row[2].to_owned());
                x.details.insert("code_source".into(), row[5].to_owned());
                (&row[0], &row[1], &row[6], &row[3])
            } else {
                // CV1027's four source columns do not include a province code.
                let Some([(p, pn)]) = parents.get(&search_key(&row[3])).map(Vec::as_slice) else {
                    return Err("parent_code");
                };
                (p.as_str(), pn.as_str(), &row[1], &row[2])
            };
            if !digits(code, 5) {
                return Err("official_code");
            }
            x.parent_code = Some(province.to_owned());
            x.official_code = Some(code.to_owned());
            parent = Some((province.to_owned(), province_name.to_owned()));
            ("commune", code, name)
        }
        ETHNIC => {
            if !digits(&row[0], 2) || !matches!(row[0].parse::<u8>(), Ok(1..=54)) {
                return Err("code");
            }
            x.aliases = row[2].to_owned();
            ("ethnicity", &row[0], &row[1])
        }
        JOB => ("occupation", &row[0], &row[1]),
        PL01 => {
            x.details.insert("chapter".into(), row[2].to_owned());
            x.details.insert("stt".into(), row[0].to_owned());
            ("technical_pl01", &row[1], &row[3])
        }
        PL02 => {
            for (k, v) in ["stt_trong_chuong", "chapter", "ma_lien_ket_pl01"]
                .into_iter()
                .zip(row.iter().skip(1))
            {
                x.details.insert(k.to_owned(), v.to_owned());
            }
            ("technical_pl02", &row[0], &row[4])
        }
        CLS => {
            if !digits(&row[2], 7) {
                return Err("code");
            }
            for (k, v) in [
                "group",
                "position",
                "",
                "",
                "tech_code",
                "tech_name",
                "loinc",
                "loinc_name",
                "component",
                "property",
                "timing",
                "specimen",
                "method",
                "unit",
            ]
            .into_iter()
            .zip(row.iter())
            {
                if !k.is_empty() {
                    x.details.insert(k.to_owned(), v.to_owned());
                }
            }
            ("clinical_index", &row[2], &row[3])
        }
        _ => return Err("header"),
    };
    if !valid_text(code, 80) || clean(code) != code {
        return Err("code");
    }
    if !valid_text(name, 300) {
        return Err("name");
    }
    x.code = code.to_owned();
    x.name = name.to_owned();
    Ok((kind, x, parent))
}

pub(super) fn parse(command: &str, bytes: &[u8], parents: &Parents) -> Result<Parsed> {
    let mut result = Parsed::default();
    let text = match std::str::from_utf8(bytes) {
        Ok(t) => t.strip_prefix('\u{feff}').unwrap_or(t),
        Err(e) => {
            let line = 1 + bytes[..e.valid_up_to()]
                .iter()
                .filter(|&&c| c == b'\n')
                .count();
            result.error(line, "utf8");
            return Ok(result);
        }
    };
    if text.lines().take(20_002).count() > 20_001 {
        return Err(invalid("count"));
    }
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.as_bytes());
    let h = reader.headers().map_err(|_| invalid("header"))?;
    let header_len = h.len();
    let h = h.iter().collect::<Vec<_>>().join(",");
    if !header(command, &h) || header_len != h.split(',').count() {
        result.error(1, "header");
        return Ok(result);
    }
    for (n, line) in text.lines().enumerate() {
        if !well_quoted(line) {
            result.error(n + 1, "csv");
        }
    }
    if result.errors > 0 {
        return Ok(result);
    }
    let mut provinces = BTreeMap::new();
    let mut province_names = HashMap::new();
    let mut seen = HashSet::new();
    let mut names = HashSet::new();
    for (n, record) in reader.records().enumerate() {
        let line = n + 2;
        let Ok(record) = record else {
            result.error(line, "csv");
            continue;
        };
        if record.len() != header_len
            || record
                .iter()
                .any(|s| s.chars().count() > 4000 || s.chars().any(char::is_control))
        {
            result.error(line, "columns");
            continue;
        }
        let (kind, x, parent) = match item(&h, &record, parents) {
            Ok(row) => row,
            Err(field) => {
                result.error(line, field);
                continue;
            }
        };
        if !seen.insert(x.code.clone()) {
            result.error(line, "duplicate_code");
            continue;
        }
        if matches!(kind, "commune" | "ethnicity")
            && !names.insert((x.parent_code.clone(), clean(&x.name).to_lowercase()))
        {
            result.error(line, "duplicate_name");
            continue;
        }
        if let Some((code, name)) = parent {
            if provinces.get(&code).is_some_and(|v| v != &name)
                || province_names.get(&name).is_some_and(|v| v != &code)
            {
                result.error(line, "parent_code");
                continue;
            }
            province_names.insert(name.clone(), code.clone());
            provinces.insert(code, name);
        }
        result.rows.entry(kind).or_default().push(x);
    }
    if result.rows.is_empty() && result.errors == 0 {
        result.error(2, "items");
    }
    if !provinces.is_empty() {
        result.rows.insert(
            "province",
            provinces
                .into_iter()
                .map(|(code, name)| Item {
                    code,
                    name,
                    ..Item::default()
                })
                .collect(),
        );
    }
    if let Some(rows) = result.rows.get_mut("ethnicity") {
        for (code, name) in [("FOREIGN", "Người nước ngoài"), ("UNKNOWN", "Không rõ")] {
            rows.push(Item {
                code: code.to_owned(),
                name: name.to_owned(),
                ..Item::default()
            });
        }
    }
    Ok(result)
}
