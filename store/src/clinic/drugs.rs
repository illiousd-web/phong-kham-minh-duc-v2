//! Offline CLI import and doctor-only lookup. Import diagnostics identify the
//! row and field but never echo CSV contents, credentials or database errors.
use super::*;
use domain::drugs::drug_key;
use std::collections::HashSet;

struct Drug {
    code: String,
    name: String,
    name_key: String,
    ingredient: String,
    ingredient_key: String,
    strength: String,
}

type Import<T> = std::result::Result<T, String>;

// The csv reader is intentionally permissive about stray/unclosed quotes.
// Our file format has one record per line; require balanced, escaped quotes.
fn valid_record(line: &str) -> bool {
    enum State {
        Start,
        Plain,
        Quoted,
        Closed,
    }
    use State::*;
    let mut state = Start;
    for byte in line.bytes() {
        state = match (state, byte) {
            (_, 0 | b'\r') => return false,
            (Quoted, b'"') => Closed,
            (Quoted, _) => Quoted,
            (_, b',') => Start,
            (Start | Closed, b'"') => Quoted,
            (Closed, _) | (_, b'"') => return false,
            _ => Plain,
        };
    }
    !line.is_empty() && !matches!(state, Quoted)
}

fn parse(bytes: &[u8]) -> Import<Vec<Drug>> {
    let text = std::str::from_utf8(bytes).map_err(|e| {
        let line = bytes[..e.valid_up_to()]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1;
        format!("CSV thuốc dòng {line}: không phải UTF-8")
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (i, line) in text.lines().enumerate() {
        if !valid_record(line) {
            return Err(format!("CSV thuốc dòng {}: sai định dạng", i + 1));
        }
    }
    let mut csv = csv::Reader::from_reader(text.as_bytes());
    let header_error = "CSV thuốc dòng 1: cần tiêu đề code,name,ingredient,strength";
    if !csv.headers().map_err(|_| header_error)?.iter().eq([
        "code",
        "name",
        "ingredient",
        "strength",
    ]) {
        return Err(header_error.into());
    }
    let mut codes = HashSet::new();
    let mut names = HashSet::new();
    let mut drugs = Vec::new();
    for (i, record) in csv
        .deserialize::<(String, String, String, String)>()
        .enumerate()
    {
        let error = |why: &str| format!("CSV thuốc dòng {}: {why}", i + 2);
        let (code, name, ingredient, strength) = record.map_err(|_| error("cần đúng 4 cột"))?;
        if !(1..=64).contains(&code.len())
            || !code.bytes().enumerate().all(|(i, c)| {
                c.is_ascii_uppercase() || c.is_ascii_digit() || i > 0 && matches!(c, b'.' | b'-')
            })
        {
            return Err(error("mã không hợp lệ"));
        }
        let key = |value: &str, field: &str| {
            if value.chars().count() > 300 {
                return Err(error(&format!("{field} quá 300 ký tự")));
            }
            let k = drug_key(value);
            if !k.chars().any(char::is_alphanumeric) || (field != "strength" && k.len() > 1024) {
                return Err(error(&format!("{field} không hợp lệ")));
            }
            Ok(k)
        };
        let name_key = key(&name, "name")?;
        let ingredient_key = key(&ingredient, "ingredient")?;
        key(&strength, "strength")?;
        if !codes.insert(code.clone()) {
            return Err(error("trùng mã"));
        }
        if !names.insert(name_key.clone()) {
            return Err(error("trùng khóa tên thuốc"));
        }
        drugs.push(Drug {
            code,
            name,
            name_key,
            ingredient,
            ingredient_key,
            strength,
        });
    }
    if drugs.is_empty() {
        return Err("CSV thuốc: không có dòng dữ liệu".into());
    }
    Ok(drugs)
}

impl Session<'_> {
    pub async fn import_drugs(&self, bytes: &[u8]) -> Import<()> {
        self.require(Permission::Admin)
            .map_err(|_| "Cần phiên quản trị")?;
        let drugs = parse(bytes)?;
        let db_error = "Không nhập được danh mục thuốc vào CSDL";
        self.tx
            .batch_execute("LOCK TABLE v2.drugs IN SHARE ROW EXCLUSIVE MODE")
            .await
            .map_err(|_| db_error)?;

        // Check the entire batch against active keys *before* changing names:
        // never let an earlier rename silently free a name for another code.
        let codes: Vec<_> = drugs.iter().map(|d| d.code.as_str()).collect();
        let keys: Vec<_> = drugs.iter().map(|d| d.name_key.as_str()).collect();
        if let Some(row) = self
            .tx
            .query_opt(
                "SELECT r.n FROM unnest($1::text[], $2::text[]) WITH ORDINALITY r(code, key, n)
             JOIN v2.drugs d ON d.name_key=r.key AND d.code<>r.code ORDER BY r.n LIMIT 1",
                &[&codes, &keys],
            )
            .await
            .map_err(|_| db_error)?
        {
            let line = row.get::<_, i64>(0) + 1;
            return Err(format!(
                "CSV thuốc dòng {line}: trùng khóa tên thuốc với mã khác trong danh mục"
            ));
        }
        let stmt = self
            .tx
            .prepare(
                "INSERT INTO v2.drugs AS d (code,name,name_key,ingredient,ingredient_key,strength)
             VALUES ($1,$2,$3,$4,$5,$6)
             ON CONFLICT (code) DO UPDATE SET name=excluded.name,name_key=excluded.name_key,
               ingredient=excluded.ingredient,ingredient_key=excluded.ingredient_key,
               strength=excluded.strength,revision=d.revision+1
             WHERE (d.name,d.name_key,d.ingredient,d.ingredient_key,d.strength)
               IS DISTINCT FROM (excluded.name,excluded.name_key,excluded.ingredient,
                                 excluded.ingredient_key,excluded.strength)",
            )
            .await
            .map_err(|_| db_error)?;
        for d in drugs {
            self.tx
                .execute(
                    &stmt,
                    &[
                        &d.code,
                        &d.name,
                        &d.name_key,
                        &d.ingredient,
                        &d.ingredient_key,
                        &d.strength,
                    ],
                )
                .await
                .map_err(|_| db_error)?;
        }
        self.log_clinic("drugs.import", None, None)
            .await
            .map_err(|_| db_error.into())
    }

    pub async fn drugs(&self, q: Option<&str>, after: Option<&str>) -> Result<Value> {
        self.require(Permission::Examine)?;
        let q = drug_key(q.unwrap_or(""));
        let after = after.unwrap_or("");
        if after.contains('\0') {
            return Err(Error::Invalid);
        }
        let rows = self.tx.query(
            "SELECT code,name,ingredient,strength,revision FROM v2.drugs
             WHERE code>$1 AND (strpos(code,$2)>0 OR strpos(name_key,$3)>0 OR strpos(ingredient_key,$3)>0)
             ORDER BY code LIMIT 51",
            &[&after, &q.to_ascii_uppercase(), &q]).await?;
        let items = rows
            .iter()
            .map(|row| {
                json!({
                    "code": row.get::<_, &str>(0),
                    "name": row.get::<_, &str>(1),
                    "ingredient": row.get::<_, &str>(2),
                    "strength": row.get::<_, &str>(3),
                    "revision": row.get::<_, i64>(4)
                })
            })
            .collect();
        Ok(page(items, 50, "code"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = "code,name,ingredient,strength\n";

    #[test]
    fn demo_and_quoted_csv_keep_display_fields() {
        let drugs = parse(include_bytes!("../../../docs/drugs.fake.csv")).unwrap();
        assert_eq!(drugs.len(), 3);
        assert_eq!(drugs[0].ingredient_key, drugs[2].ingredient_key);
        let csv = format!("\u{feff}{HEADER}A,\"  Đỏ, \"\"Mẫu\"\"  \",Hoạ\u{200d}t chất,Mẫu\r\n");
        let d = parse(csv.as_bytes()).unwrap().pop().unwrap();
        assert_eq!(d.name, "  Đỏ, \"Mẫu\"  ");
        assert_eq!(d.name_key, "do, \"mau\"");
        assert_eq!(d.ingredient, "Hoạ\u{200d}t chất");
        assert_eq!(d.ingredient_key, "hoat chat");
    }

    #[test]
    fn rejects_entire_csv_on_collision_or_bad_record() {
        for bad in [
            "A,Khác,B,C",
            "B,D\u{2060}O,B,C",
            "B,Đo\u{309},C,D",
            "B,Khác,C",
            "B,X,C,D,E",
            "B,X,,D",
            "B,X,C,  ",
            "B,\u{feff},C,D",
            "B,X,C,\u{200b}",
            "B,!,C,D",
            "B.,X,?,D",
            "a,X,C,D",
            "B,X,C,\"D",
            "B,X,\"C\"x,D",
            "B,X,C,D\"",
            "B,X,\0,D",
            "",
        ] {
            let csv = format!("{HEADER}A,Đỏ,B,C\n{bad}\n");
            assert!(
                parse(csv.as_bytes()).is_err_and(|e| e.contains("dòng 3")),
                "{bad:?}"
            );
        }
        assert!(parse(HEADER.as_bytes()).is_err());
        assert!(parse(b"code,name,strength,ingredient\nA,B,C,D").is_err());
        assert!(parse(b"\xff").is_err());
    }
}
