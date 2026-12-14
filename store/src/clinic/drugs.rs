//! Offline CLI import and doctor-only lookup. Import diagnostics identify the
//! row and field but never echo CSV contents, credentials or database errors.
use super::*;
use domain::drugs::drug_key;
use std::collections::HashSet;

struct Drug {
    code: String,
    name: String,
    name_key: String,
    ingredients: Vec<(String, String)>,
    strength: String,
}

type Import<T> = std::result::Result<T, String>;

// The synthetic format recognizes one separator only. Do not interpret
// compound names or guess whether punctuation means a mixture.
pub(super) fn valid_ingredient_key(key: &str) -> bool {
    key.len() <= 1024
        && key.chars().any(char::is_alphanumeric)
        && !key.contains(['+', ';', ',', '/', '|', '&'])
}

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
        // Keep the original 300-character CSV cell bound. With separators
        // and at least one character per part this gives at most 150 parts.
        if ingredient.chars().count() > 300 {
            return Err(error("ingredient quá 300 ký tự"));
        }
        let mut ingredients = Vec::new();
        let mut seen = HashSet::new();
        for part in ingredient.split(';') {
            let part_key = key(part, "ingredient")?;
            if !valid_ingredient_key(&part_key) {
                return Err(error("dùng dấu chấm phẩy ASCII (;) để tách hoạt chất"));
            }
            if !seen.insert(part_key.clone()) {
                return Err(error("trùng khóa hoạt chất trong cùng thuốc"));
            }
            ingredients.push((part.to_owned(), part_key));
        }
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
            ingredients,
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
            .batch_execute("LOCK TABLE v2.drugs, v2.drug_ingredients IN SHARE ROW EXCLUSIVE MODE")
            .await
            .map_err(|_| db_error)?;

        // Check the entire batch against active keys *before* changing names:
        // never let an earlier rename silently free a name for another code.
        let codes: Vec<_> = drugs.iter().map(|d| d.code.as_str()).collect();
        if self
            .tx
            .query_one(
                "SELECT EXISTS(SELECT FROM v2.controlled_policies WHERE drug_code=ANY($1::text[]))",
                &[&codes],
            )
            .await
            .map_err(|_| db_error)?
            .get(0)
        {
            self.guard_controlled().await.map_err(|_| db_error)?;
        }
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
        // Compare both ordered arrays, including the original spelling.
        // A change to any parent or child field advances the revision once.
        let upsert = self.tx.prepare(
            "INSERT INTO v2.drugs AS d (code,name,name_key,strength,ingredient_count,ingredients_verified)
             VALUES ($1,$2,$3,$4,cardinality($5::text[]),true)
             ON CONFLICT (code) DO UPDATE SET name=excluded.name,name_key=excluded.name_key,
               strength=excluded.strength,revision=d.revision+1,
               ingredient_count=excluded.ingredient_count,ingredients_verified=true
             WHERE NOT d.ingredients_verified
                OR (d.name,d.name_key,d.strength,d.ingredient_count)
                   IS DISTINCT FROM (excluded.name,excluded.name_key,excluded.strength,excluded.ingredient_count)
                OR ARRAY(SELECT i.name FROM v2.drug_ingredients i
                         WHERE i.drug_code=$1 ORDER BY i.position) <> $5
                OR ARRAY(SELECT i.name_key FROM v2.drug_ingredients i
                         WHERE i.drug_code=$1 ORDER BY i.position) <> $6::text[]
                OR EXISTS (SELECT FROM v2.drug_ingredients i
                           WHERE i.drug_code=$1 AND i.position>d.ingredient_count)"
        ).await.map_err(|_| db_error)?;
        let insert_parts = self
            .tx
            .prepare(
                "INSERT INTO v2.drug_ingredients(drug_code,position,name,name_key)
             SELECT $1,p.n::integer,p.name,p.name_key
             FROM unnest($2::text[],$3::text[]) WITH ORDINALITY p(name,name_key,n)",
            )
            .await
            .map_err(|_| db_error)?;
        for (i, d) in drugs.into_iter().enumerate() {
            let (parts, part_keys): (Vec<_>, Vec<_>) = d.ingredients.into_iter().unzip();
            let changed = self
                .tx
                .execute(
                    &upsert,
                    &[
                        &d.code,
                        &d.name,
                        &d.name_key,
                        &d.strength,
                        &parts,
                        &part_keys,
                    ],
                )
                .await
                .map_err(|e| {
                    if e.as_db_error().and_then(|db| db.constraint()) == Some("stock_catalog_identity") {
                        format!("CSV thuốc dòng {}: mã thuốc đã gắn kho, không thể đổi danh mục. Dùng mã và tên phân biệt mới", i+2)
                    } else {
                        db_error.to_owned()
                    }
                })?;
            if changed == 0 {
                continue;
            }
            self.tx
                .execute(
                    "DELETE FROM v2.drug_ingredients WHERE drug_code=$1",
                    &[&d.code],
                )
                .await
                .map_err(|_| db_error)?;
            self.tx
                .execute(&insert_parts, &[&d.code, &parts, &part_keys])
                .await
                .map_err(|_| db_error)?;
            // Compare the finished formulation, never the temporary empty
            // ingredient list during replace. Keep this latch in the same
            // locked import transaction; even a later revert cannot clear it.
            self.tx
                .query_one("SELECT v2.controlled_note_identity_change($1)", &[&d.code])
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
        // Filter with EXISTS rather than a filtering join: a match on a
        // single ingredient must still return every part in original order.
        let rows = self.tx.query(
            "SELECT d.code,d.name,d.strength,d.revision,
                    ARRAY(SELECT i.name FROM v2.drug_ingredients i
                          WHERE i.drug_code=d.code ORDER BY i.position) AS ingredients,
                    ARRAY(SELECT i.name_key FROM v2.drug_ingredients i
                          WHERE i.drug_code=d.code ORDER BY i.position) AS ingredient_keys,
                    d.ingredients_verified AND d.ingredient_count=(
                        SELECT count(*) FROM v2.drug_ingredients i WHERE i.drug_code=d.code)
                    AND NOT EXISTS (SELECT FROM v2.drug_ingredients i
                                    WHERE i.drug_code=d.code AND i.position>d.ingredient_count) AS verified
             FROM v2.drugs d
             WHERE d.code>$1 AND (strpos(d.code,$2)>0 OR strpos(d.name_key,$3)>0
                   OR EXISTS (SELECT FROM v2.drug_ingredients i
                              WHERE i.drug_code=d.code AND strpos(i.name_key,$3)>0))
             ORDER BY d.code LIMIT 51",
            &[&after, &q.to_ascii_uppercase(), &q]).await?;
        let items = rows
            .iter()
            .map(|row| {
                let parts = row.get::<_, Vec<String>>("ingredients");
                let keys = row.get::<_, Vec<String>>("ingredient_keys");
                let verified = row.get::<_, bool>("verified")
                    && parts
                        .iter()
                        .zip(&keys)
                        .all(|(part, key)| valid_ingredient_key(key) && drug_key(part) == *key);
                json!({
                    "code": row.get::<_, &str>("code"),
                    "name": row.get::<_, &str>("name"),
                    "ingredients": parts,
                    "ingredients_verified": verified,
                    "strength": row.get::<_, &str>("strength"),
                    "revision": row.get::<_, i64>("revision")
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
        assert_eq!(drugs.len(), 4);
        assert_eq!(drugs[0].ingredients, drugs[2].ingredients);
        assert_eq!(
            drugs[3].ingredients,
            [
                ("Chất Mẫu Một".to_owned(), "chat mau mot".to_owned()),
                ("Chất Mẫu Hai".to_owned(), "chat mau hai".to_owned())
            ]
        );
        let csv = format!("\u{feff}{HEADER}A,\"  Đỏ, \"\"Mẫu\"\"  \",Hoạ\u{200d}t chất,Mẫu\r\n");
        let d = parse(csv.as_bytes()).unwrap().pop().unwrap();
        assert_eq!(d.name, "  Đỏ, \"Mẫu\"  ");
        assert_eq!(d.name_key, "do, \"mau\"");
        assert_eq!(d.ingredients[0].0, "Hoạ\u{200d}t chất");
        assert_eq!(d.ingredients[0].1, "hoat chat");
    }

    #[test]
    fn validates_every_component_after_normalization() {
        for bad in [
            ";X",
            "X;",
            "X;;Y",
            "X; ",
            "X;\u{2060}",
            "X;!",
            "X;Y;X",
            "Đỏ;D\u{200d}O",
            "A+B",
            "A＋B",
            "A；B",
            "A/B",
            "A|B",
            "A&B",
            "\"A,B\"",
        ] {
            let csv = format!("{HEADER}A,Tên,{bad},Mức\n");
            assert!(
                parse(csv.as_bytes()).is_err_and(|e| e.contains("dòng 2")),
                "{bad:?}"
            );
        }
        let csv = format!("{HEADER}A,Tên,{};B,Mức\n", "A".repeat(299));
        assert!(parse(csv.as_bytes()).is_err());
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
