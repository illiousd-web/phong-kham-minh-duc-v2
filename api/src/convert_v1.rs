//! KD1 offline conversion. No environment database configuration, credentials,
//! HTTP, patient fields or data-derived logging in this entry point.
use serde::{Deserialize, Deserializer, Serialize, de};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
use store::clinic::catalogs::{
    BARE_CR_MESSAGE, IMAGING_CONVERT_HEADER, LAB_CONVERT_HEADER, MAX_BYTES, bare_cr_line,
    compact_imaging_sections, validate_imaging_conversion, validate_lab_conversion,
};

const HELP: &str = "Dùng: api convert-v1 {icd|lab|imaging} --input <CSV nguồn> --mapping <JSON ánh xạ> (--output <CSV mới> | --validate-only)\nKiểm tệp đã chuyển: api convert-v1 {icd|lab|imaging} --input <CSV v2> --validate-only\nKhông kết nối CSDL. Báo cáo JSON ra stdout. Sau bước này chạy dry-run bộ nạp trên CSDL kiểm thử đã chuẩn bị. Xem docs/CHUYEN_DOI_DANH_MUC_KD1.md.";
const MAX_ROWS: usize = 20_000;
const MAX_COLUMNS: usize = 256;
const MAX_MAP: u64 = 64 * 1024;
// Headers only, from pinned V1 app/d0_sources.py (HEADERS["icd10"]).
// These do not have faithful targets in v2.icd. Omission needs explicit
// operator review; never promote hierarchy metadata to a direct parent.
const ICD_LEGACY_NO_TARGET: &[&str] = &[
    "stt",
    "chuong",
    "pham_vi_chuong",
    "ten_chuong_en",
    "ten_chuong_vi",
    "ma_khoi",
    "ten_khoi_en",
    "ten_khoi_vi",
    "ma_tieu_khoi_1",
    "ten_tieu_khoi_1_en",
    "ten_tieu_khoi_1_vi",
    "ma_tieu_khoi_2",
    "ten_tieu_khoi_2_en",
    "ten_tieu_khoi_2_vi",
    "ma_nhom_3_ky_tu",
    "ten_nhom_en",
    "ten_nhom_vi",
    "ma_benh_khong_dau",
    "ten_benh_en",
    "huong_dan_ma_hoa_en",
    "huong_dan_ma_hoa_vi",
    "khong_dung_lam_benh_chinh",
    "khong_khuyen_khich_lam_benh_chinh",
    "khong_dung_vi_co_ma_chi_tiet_hon",
    "chi_dung_nguyen_nhan_tu_vong",
    "chi_o_nu",
    "chi_o_nam",
];

#[derive(Clone, Copy)]
enum Kind {
    Icd,
    Lab,
    Imaging,
}
impl Kind {
    fn header(self) -> &'static str {
        match self {
            Self::Icd => "code,name,parent",
            Self::Lab => LAB_CONVERT_HEADER,
            Self::Imaging => IMAGING_CONVERT_HEADER,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Icd => "icd",
            Self::Lab => "lab",
            Self::Imaging => "imaging",
        }
    }
    fn optional(self, column: &str) -> bool {
        match self {
            Self::Icd => column == "parent",
            Self::Lab => matches!(
                column,
                "decimals"
                    | "sex"
                    | "min_age_days"
                    | "max_age_days"
                    | "low"
                    | "high"
                    | "critical_low"
                    | "critical_high"
            ),
            Self::Imaging => matches!(column, "code" | "name" | "sections"),
        }
    }
}

fn unique_columns<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    struct Unique;
    impl<'de> de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("đối tượng ánh xạ không trùng cột đích")
        }
        fn visit_map<A: de::MapAccess<'de>>(self, mut a: A) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::new();
            while let Some((key, value)) = a.next_entry()? {
                if map.insert(key, value).is_some() {
                    return Err(de::Error::custom("Cột đích bị khai hai lần"));
                }
            }
            Ok(map)
        }
    }
    d.deserialize_map(Unique)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mapping {
    #[serde(deserialize_with = "unique_columns")]
    columns: BTreeMap<String, String>,
    #[serde(default)]
    blank: Vec<String>,
    #[serde(default)]
    acknowledge_no_target: Vec<String>,
}

#[derive(Serialize)]
struct Issue {
    file: &'static str,
    line: usize,
    // Numeric source position only; guessed headers can themselves contain PII.
    source_column: Option<usize>,
    target_field: Option<String>,
    reason: &'static str,
}

#[derive(Serialize)]
struct Report {
    group: &'static str,
    validate_only: bool,
    count_complete: bool,
    input_rows: usize,
    accepted_rows: usize,
    output_rows: usize,
    output: &'static str,
    rejected_rows: usize,
    rows_with_errors: usize,
    duplicate_rows: usize,
    issues: Vec<Issue>,
    warnings: Vec<&'static str>,
}

impl Report {
    fn new(kind: Kind, validate_only: bool) -> Self {
        let mut warnings = vec![
            "Chỉ chấp nhận ánh xạ tiêu đề do người phụ trách duyệt; không suy mã, giá, đơn vị hoặc thông số lâm sàng.",
        ];
        if !matches!(kind, Kind::Icd) {
            warnings.push("Mã dịch vụ được kiểm cú pháp ở bước offline; phải chạy dry-run bộ nạp v2 để kiểm mã QĐ1227 trên CSDL đích.");
        }
        Self {
            group: kind.name(),
            validate_only,
            count_complete: true,
            input_rows: 0,
            accepted_rows: 0,
            output_rows: 0,
            output: "none",
            rejected_rows: 0,
            rows_with_errors: 0,
            duplicate_rows: 0,
            issues: Vec::new(),
            warnings,
        }
    }
    fn issue(
        &mut self,
        file: &'static str,
        line: usize,
        col: Option<usize>,
        field: Option<&str>,
        reason: &'static str,
    ) {
        self.issues.push(Issue {
            file,
            line,
            source_column: col,
            target_field: field.map(str::to_owned),
            reason,
        });
    }
    fn source_error(
        &mut self,
        line: usize,
        col: Option<usize>,
        field: Option<&str>,
        reason: &'static str,
    ) {
        self.issue("CSV nguồn", line, col, field, reason);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Start,
    Plain,
    Quoted,
    AfterQuote,
}

struct Record<'a> {
    line: usize,
    fields: Vec<String>,
    raw: &'a [u8],
}

fn source_records<'a>(bytes: &'a [u8], report: &mut Report) -> Vec<Record<'a>> {
    // The splitter and csv::Reader must never disagree about a record boundary.
    if let Some(line) = bare_cr_line(bytes) {
        report.source_error(line, None, None, BARE_CR_MESSAGE);
        report.count_complete = false;
        return Vec::new();
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut records = Vec::new();
    let mut state = State::Start;
    let (mut start, mut line, mut first, mut col) = (0, 1, 1, 1);
    let mut pos = 0;
    while pos < bytes.len() {
        let b = bytes[pos];
        let eol = b == b'\n' || (b == b'\r' && bytes.get(pos + 1) == Some(&b'\n'));
        if eol {
            if state != State::Quoted {
                records.push(Record {
                    line: first,
                    fields: vec![],
                    raw: &bytes[start..pos],
                });
                start = pos + if b == b'\r' { 2 } else { 1 };
                first = line + 1;
                col = 1;
                state = State::Start;
            }
            line += 1;
            pos += if b == b'\r' { 2 } else { 1 };
            if records.len() > MAX_ROWS + 1 {
                report.source_error(first, None, None, "Vượt giới hạn 20.000 dòng dữ liệu.");
                report.count_complete = false;
                return records;
            }
            continue;
        }
        state = match (state, b) {
            (State::Quoted, b'"') => State::AfterQuote,
            (State::AfterQuote, b'"') | (State::Start, b'"') => State::Quoted,
            (State::Quoted, _) => State::Quoted,
            (_, b',') => {
                col += 1;
                if col > MAX_COLUMNS {
                    report.source_error(line, Some(col), None, "Vượt giới hạn 256 cột nguồn.");
                    report.count_complete = false;
                    return records;
                }
                State::Start
            }
            (State::AfterQuote, _) | (_, b'"') => {
                report.source_error(
                    line,
                    Some(col),
                    None,
                    "Dấu ngoặc kép sai cú pháp; không thể đếm phần sau.",
                );
                report.count_complete = false;
                return records;
            }
            _ => State::Plain,
        };
        pos += 1;
    }
    if state == State::Quoted {
        report.source_error(
            first,
            Some(col),
            None,
            "Trường trong ngoặc kép chưa đóng; không thể đếm đầy đủ.",
        );
        report.count_complete = false;
    } else if start < bytes.len() {
        records.push(Record {
            line: first,
            fields: vec![],
            raw: &bytes[start..],
        });
    }
    if records.len() > MAX_ROWS + 1 {
        report.source_error(first, None, None, "Vượt giới hạn 20.000 dòng dữ liệu.");
    }
    for (i, r) in records.iter_mut().enumerate() {
        if r.raw.starts_with(b"\xef\xbb\xbf") {
            report.source_error(r.line, Some(1), None, "Chỉ chấp nhận một BOM ở đầu tệp.");
            continue;
        }
        let mut rd = csv::ReaderBuilder::new()
            .has_headers(false)
            .from_reader(r.raw);
        match rd.records().next() {
            Some(Ok(row)) => {
                r.fields = row
                    .iter()
                    .map(|f| {
                        if i == 0 {
                            f.to_owned()
                        } else {
                            f.trim().to_owned()
                        }
                    })
                    .collect()
            }
            Some(Err(e)) => {
                let c = match e.kind() {
                    csv::ErrorKind::Utf8 { err, .. } => Some(err.field() + 1),
                    _ => None,
                };
                report.source_error(r.line, c, None, "CSV không hợp lệ hoặc không phải UTF-8.");
            }
            None => report.source_error(r.line, Some(1), None, "Dòng CSV trống."),
        }
    }
    records
}

fn bindings(kind: Kind, header: &[String], m: &Mapping, r: &mut Report) -> Vec<Option<usize>> {
    let dst: Vec<_> = kind.header().split(',').collect();
    let mut taken = BTreeSet::new();
    let mut at = BTreeMap::new();
    let mut blanks = BTreeSet::new();
    for (idx, c) in header.iter().enumerate() {
        if c.trim().is_empty() || c.chars().any(char::is_control) {
            r.source_error(1, Some(idx + 1), None, "Tiêu đề không hợp lệ.");
        }
        if at.insert(c.as_str(), idx).is_some() {
            r.source_error(1, Some(idx + 1), None, "Tiêu đề nguồn bị trùng.");
        }
    }
    let bad_map = |r: &mut Report, msg| r.issue("JSON ánh xạ", 0, None, None, msg);
    for c in &m.blank {
        if !dst.contains(&c.as_str())
            || !kind.optional(c)
            || !blanks.insert(c.as_str())
            || m.columns.contains_key(c)
        {
            bad_map(
                r,
                "Khai cột để trống không hợp lệ, bị trùng hoặc đã có ánh xạ nguồn.",
            );
        }
    }
    for c in m.columns.keys() {
        if !dst.contains(&c.as_str()) {
            bad_map(r, "Ánh xạ có cột đích lạ.");
        }
    }
    let bind = dst
        .into_iter()
        .map(|c| {
            if blanks.contains(c) {
                return None;
            }
            match m
                .columns
                .get(c)
                .and_then(|name| at.get(name.as_str()).copied())
            {
                Some(index) => {
                    if !taken.insert(index) {
                        r.source_error(
                            1,
                            Some(index + 1),
                            Some(c),
                            "Một cột nguồn không được ánh xạ vào hai cột đích.",
                        );
                    }
                    Some(index)
                }
                None => {
                    r.source_error(
                        1,
                        None,
                        Some(c),
                        "Thiếu cột nguồn đã duyệt cho trường đích. Không tự điền.",
                    );
                    None
                }
            }
        })
        .collect();
    let uses_legacy_icd = matches!(kind, Kind::Icd)
        && m.columns.get("code").is_some_and(|s| s == "ma_benh")
        && m.columns.get("name").is_some_and(|s| s == "ten_benh_vi");
    for c in &m.acknowledge_no_target {
        if !uses_legacy_icd
            || !ICD_LEGACY_NO_TARGET.contains(&c.as_str())
            || !at.get(c.as_str()).is_some_and(|&n| taken.insert(n))
        {
            bad_map(
                r,
                "Cột không có đích chưa được xác minh, không có trong tệp, đã ánh xạ hoặc đã khai nhận.",
            );
        }
    }
    if !m.acknowledge_no_target.is_empty() {
        r.warnings.push("ICD: cột cây phân cấp/chú giải/hạn chế mã của v1 được người duyệt xác nhận không có đích v2; không chuyển các trường đó. Không tự suy mã cha.");
    }
    if matches!(kind, Kind::Icd) && blanks.contains("parent") {
        r.warnings.push("ICD: hồ sơ ánh xạ xác nhận toàn bộ hàng đầu vào là gốc; không dùng để làm phẳng cây có thật.");
    }
    for n in (0..header.len()).filter(|n| !taken.contains(n)) {
        r.source_error(
            1,
            Some(n + 1),
            None,
            "Tiêu đề nguồn lạ hoặc không có trong ánh xạ.",
        );
    }
    bind
}

fn convert(
    bytes: &[u8],
    m: &Mapping,
    kind: Kind,
    r: &mut Report,
    canonical_only: bool,
) -> Option<Vec<u8>> {
    let source = source_records(bytes, r);
    r.input_rows = source.len().saturating_sub(1);
    r.rejected_rows = r.input_rows;
    if !r.count_complete {
        return None;
    }
    if source.is_empty() {
        r.source_error(1, None, None, "Tệp nguồn rỗng hoặc thiếu tiêu đề.");
        return None;
    }
    if canonical_only && source[0].raw != kind.header().as_bytes() {
        r.source_error(
            1,
            None,
            None,
            "Tệp v2 phải có tiêu đề chính xác, theo đúng thứ tự của bộ nạp.",
        );
        return None;
    }
    let bind = bindings(kind, &source[0].fields, m, r);
    if r.input_rows == 0 {
        r.source_error(2, None, None, "Tệp chỉ có tiêu đề; thiếu dòng dữ liệu.");
    }
    if !r.issues.is_empty() {
        return None;
    }
    let headers: Vec<_> = kind.header().split(',').collect();
    let mut writer = csv::WriterBuilder::new()
        .terminator(csv::Terminator::CRLF)
        .from_writer(Vec::new());
    writer.write_record(&headers).ok()?;
    let mut source_lines = Vec::new();
    let mut keys = BTreeSet::new();
    let mut duplicates = BTreeSet::new();
    for row in &source[1..] {
        if row.fields.len() != source[0].fields.len() {
            r.source_error(
                row.line,
                Some(row.fields.len().min(source[0].fields.len()) + 1),
                None,
                "Số ô không khớp tiêu đề.",
            );
            continue;
        }
        let mut fields: Vec<_> = bind
            .iter()
            .map(|c| c.map_or("", |i| row.fields[i].as_str()).to_owned())
            .collect();
        // The importers for lab/imaging use one physical line per record.
        // Pretty JSON may contain line breaks as formatting, but not in a label.
        if matches!(kind, Kind::Imaging) && !fields[4].is_empty() {
            match compact_imaging_sections(&fields[4]) {
                Ok(s) => fields[4] = s,
                Err(f) => {
                    r.source_error(
                        row.line,
                        bind[4].map(|i| i + 1),
                        Some(f),
                        "Mẫu JSON không đạt quy tắc bộ nạp CĐHA.",
                    );
                    continue;
                }
            }
        }
        if matches!(kind, Kind::Icd) {
            let cleaned = store::clinic::exam::normalize_icd_conversion_name(&fields[1]);
            let note = "Tên ICD được làm sạch bằng đúng quy tắc bộ nạp (NFC, khoảng trắng và ký tự định dạng đã biết).";
            if cleaned != fields[1] && !r.warnings.contains(&note) {
                r.warnings.push(note);
            }
            fields[1] = cleaned;
        }
        if let Some((i, _)) = fields
            .iter()
            .enumerate()
            .find(|(_, s)| s.chars().any(char::is_control))
        {
            r.source_error(
                row.line,
                bind[i].map(|n| n + 1),
                Some(headers[i]),
                "Trường đích không chấp nhận ký tự điều khiển/xuống dòng.",
            );
            continue;
        }
        let id: Vec<String> = match kind {
            Kind::Icd => vec![fields[0].clone()],
            Kind::Imaging => vec![fields[0].clone(), fields[2].clone()],
            Kind::Lab => [0, 1, 8, 9, 10].map(|i| fields[i].clone()).into(),
        };
        if !id.first().is_none_or(String::is_empty) && !keys.insert(id) {
            duplicates.insert(row.line);
            r.source_error(
                row.line,
                bind[0].map(|i| i + 1),
                Some(headers[0]),
                "Khóa bản ghi bị trùng.",
            );
            continue;
        }
        writer.write_record(fields).ok()?;
        source_lines.push(row.line);
        // Do not retain unlimited generated output or partial artifacts.
        if writer.get_ref().len() as u64 > MAX_BYTES {
            r.source_error(
                row.line,
                None,
                None,
                "Đầu ra vượt giới hạn 12 MiB của bộ nạp.",
            );
            break;
        }
    }
    let data = writer.into_inner().ok()?;
    if data.len() as u64 > MAX_BYTES {
        r.source_error(1, None, None, "Đầu ra vượt giới hạn 12 MiB của bộ nạp.");
        return None;
    }
    if !source_lines.is_empty() {
        match kind {
            Kind::Icd => {
                let checked = store::clinic::exam::validate_icd_standalone_csv(&data);
                for item in checked.issues {
                    let source = source_lines
                        .get((item.line as usize).saturating_sub(2))
                        .copied()
                        .unwrap_or(item.line as usize);
                    let field = item.column;
                    let col = headers
                        .iter()
                        .position(|f| *f == field)
                        .and_then(|n| bind[n])
                        .map(|n| n + 1);
                    let message = match item.code {
                        "missing_parent" => "Mã cha không có trong bộ ICD độc lập.",
                        "cyclic_parent" => "Quan hệ mã cha có vòng lặp.",
                        "invalid_code" => "Mã ICD không đúng cú pháp ASCII của bộ nạp.",
                        "invalid_name" => "Tên ICD thiếu hoặc không hợp lệ.",
                        "duplicate_code" => "Mã ICD bị trùng.",
                        _ => "Không đạt quy tắc ICD của bộ nạp v2.",
                    };
                    r.source_error(source, col, Some(field), message);
                }
            }
            _ => {
                let checks = if matches!(kind, Kind::Lab) {
                    validate_lab_conversion(&data)
                } else {
                    validate_imaging_conversion(&data)
                };
                match checks {
                    Ok(issues) => {
                        for x in issues {
                            let n = x["line"].as_u64().unwrap_or(1) as usize;
                            let line = source_lines.get(n.saturating_sub(2)).copied().unwrap_or(n);
                            let field = x["field"].as_str().unwrap_or("csv");
                            let alias = match field {
                                "inconsistent_indicator"
                                | "duplicate_indicator"
                                | "duplicate_template" => "code",
                                "overlapping_age" => "min_age_days",
                                "duplicate_service_declaration" => "service_code",
                                "section_count"
                                | "section_key"
                                | "duplicate_section_key"
                                | "section_label"
                                | "conclusion_required" => "sections",
                                _ => field,
                            };
                            let col = headers
                                .iter()
                                .position(|f| *f == alias)
                                .and_then(|i| bind[i])
                                .map(|i| i + 1);
                            if matches!(
                                field,
                                "duplicate_indicator"
                                    | "duplicate_template"
                                    | "duplicate_service_declaration"
                            ) {
                                duplicates.insert(line);
                            }
                            r.source_error(line, col, Some(field), "Không đạt quy tắc bộ nạp v2.");
                        }
                    }
                    Err(_) => {
                        r.source_error(1, None, None, "Không thể kiểm định dạng bằng bộ nạp v2.")
                    }
                }
            }
        }
    }
    r.duplicate_rows = duplicates.len();
    r.issues.is_empty().then_some(data)
}

fn read(path: &str, limit: u64) -> io::Result<Vec<u8>> {
    let f = File::open(path)?;
    if !f.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut bytes = Vec::new();
    f.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(bytes)
}

fn publish(path: &str, data: &[u8]) -> io::Result<&'static str> {
    let path = Path::new(path);
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut t = tempfile::NamedTempFile::new_in(parent)?;
    t.write_all(data)?;
    t.as_file().sync_all()?;
    match t.persist_noclobber(path) {
        Ok(_) => Ok("written"),
        Err(e)
            if e.error.kind() == io::ErrorKind::AlreadyExists
                && path.symlink_metadata()?.file_type().is_file()
                && read(path.to_str().ok_or(io::ErrorKind::InvalidInput)?, MAX_BYTES)? == data =>
        {
            Ok("identical_exists")
        }
        Err(e) => Err(e.error),
    }
}

pub(super) fn run(args: &[String]) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if args.is_empty() || args == ["--help"] || (args.len() == 2 && args[1] == "--help") {
        println!("{HELP}");
        return if args.is_empty() {
            Err("Thiếu nhóm dữ liệu".into())
        } else {
            Ok(())
        };
    }
    let kind = match args[0].as_str() {
        "icd" => Kind::Icd,
        "lab" => Kind::Lab,
        "imaging" => Kind::Imaging,
        _ => return Err(HELP.into()),
    };
    let (mut input, mut mapping, mut output, mut validate) = (None, None, None, false);
    let mut i = 1;
    while i < args.len() {
        let option = args[i].as_str();
        if option == "--validate-only" && !validate {
            validate = true;
            i += 1;
            continue;
        }
        let slot = match option {
            "--input" => &mut input,
            "--mapping" => &mut mapping,
            "--output" => &mut output,
            _ => return Err(HELP.into()),
        };
        if slot.is_some() {
            return Err(HELP.into());
        }
        *slot = Some(
            args.get(i + 1)
                .filter(|s| !s.is_empty() && !s.starts_with("--"))
                .ok_or(HELP)?
                .as_str(),
        );
        i += 2;
    }
    if validate == output.is_some() {
        return Err(HELP.into());
    }
    let input = input.ok_or(HELP)?;
    if !validate && mapping.is_none() {
        return Err(HELP.into());
    }
    let canonical_only = mapping.is_none();
    let mut r = Report::new(kind, validate);
    let source =
        read(input, MAX_BYTES).map_err(|_| "Không đọc được tệp CSV nguồn hoặc tệp vượt 12 MiB.");
    let map = match mapping {
        Some(path) => read(path, MAX_MAP).ok().and_then(|bytes| {
            serde_json::from_slice::<Mapping>(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
                .ok()
        }),
        None => Some(Mapping {
            columns: kind
                .header()
                .split(',')
                .map(|s| (s.to_owned(), s.to_owned()))
                .collect(),
            blank: vec![],
            acknowledge_no_target: vec![],
        }),
    };
    match (source, map) {
        (Ok(bytes), Some(map)) => {
            if let Some(data) = convert(&bytes, &map, kind, &mut r, canonical_only) {
                if let Some(path) = output {
                    match publish(path,&data) {
                    Ok(status)=>{r.output=status;r.output_rows=r.input_rows;}
                    Err(_)=>r.issue("CSV kết quả",0,None,None,"Không ghi được CSV kết quả. Chọn tên mới và kiểm quyền thư mục; không ghi đè tệp khác nội dung."),
                }
                }
                if r.issues.is_empty() {
                    r.accepted_rows = r.input_rows;
                    r.rejected_rows = 0;
                }
            }
        }
        (Ok(bytes), None) => {
            let source = source_records(&bytes, &mut r);
            r.input_rows = source.len().saturating_sub(1);
            r.rejected_rows = r.input_rows;
            r.issue(
                "JSON ánh xạ",
                0,
                None,
                None,
                "Không đọc được hoặc sai cấu trúc ánh xạ.",
            );
        }
        (Err(e), _) => {
            r.count_complete = false;
            r.source_error(0, None, None, e);
        }
    }
    r.rows_with_errors = r
        .issues
        .iter()
        .filter(|x| x.file == "CSV nguồn" && x.line > 1 && r.input_rows > 0)
        .map(|x| x.line)
        .collect::<BTreeSet<_>>()
        .len();
    r.issues.sort_by(|a, b| {
        (a.line, a.source_column, &a.target_field).cmp(&(b.line, b.source_column, &b.target_field))
    });
    let out = serde_json::to_string_pretty(&r)?;
    println!("{out}");
    if r.issues.is_empty() {
        Ok(())
    } else {
        Err("KD1 từ chối toàn bộ lô. Xem báo cáo JSON; không có CSV mới.".into())
    }
}
