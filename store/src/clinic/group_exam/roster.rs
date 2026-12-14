//! One physical row per member as in the K17 importers. Preview and import
//! call the same validator. Import rechecks under the batch lock and is atomic.
use super::*;

const HEADER: &str = "member_code,patient_code,full_name,birth_date";
const MAX_BYTES: usize = 256 * 1024;
const MAX_ROWS: usize = 500;
struct Person {
    row: usize,
    member_code: String,
    patient_code: Option<String>,
    full_name: String,
    search: String,
    birth: Option<Date>,
    patient: Option<i64>,
}
fn issue(row: usize, column: &str, message: &str) -> Value {
    json!({"row":row,"column":column,"message":message})
}
fn one(row: usize, line: &str, today: Date) -> std::result::Result<Person, Value> {
    let syntax = || {
        issue(
            row,
            "csv",
            "Dùng đúng 4 cột, dấu phẩy, mỗi người một dòng; kiểm tra dấu ngoặc kép.",
        )
    };
    if !catalogs::well_quoted(line) {
        return Err(syntax());
    }
    let record = csv::ReaderBuilder::new()
        .has_headers(false)
        .from_reader(line.as_bytes())
        .records()
        .next()
        .ok_or_else(syntax)?
        .map_err(|_| syntax())?;
    if record.len() != 4 {
        return Err(syntax());
    }
    let member_code = identifier(&record[0]).map_err(|_| {
        issue(
            row,
            "member_code",
            "Nhập mã thành viên 1–32 ký tự chữ không dấu, số, gạch dưới hoặc gạch ngang.",
        )
    })?;
    let patient_code = record[1].trim().to_ascii_uppercase();
    let patient_code = (!patient_code.is_empty()).then_some(patient_code);
    if patient_code.as_ref().is_some_and(|s| {
        !s.strip_prefix("BN")
            .is_some_and(|d| (8..=19).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
    }) {
        return Err(issue(row, "patient_code", "Mã bệnh nhân không hợp lệ."));
    }
    let full_name = text(&record[2], "full_name", 120)
        .ok()
        .filter(|s| !search_key(s).is_empty())
        .ok_or_else(|| issue(row, "full_name", "Họ tên cần từ 1 đến 120 ký tự."))?;
    let birth = record[3].trim();
    let birth = if birth.is_empty() {
        None
    } else {
        Some(
            day(birth, "birth_date")
                .ok()
                .filter(|&d| d <= today)
                .ok_or_else(|| {
                    issue(
                        row,
                        "birth_date",
                        "Ngày sinh dạng yyyy-MM-dd, từ năm 1900 đến hôm nay.",
                    )
                })?,
        )
    };
    Ok(Person {
        row,
        member_code,
        patient_code,
        search: search_key(&full_name),
        full_name,
        birth,
        patient: None,
    })
}
fn read(csv: &str, today: Date) -> (Vec<Person>, Vec<Value>, usize) {
    let fail = |line, col, msg| (vec![], vec![issue(line, col, msg)], 0);
    if csv.len() > MAX_BYTES || csv.trim().is_empty() {
        return fail(1, "csv", "Tệp trống hoặc quá 256 KiB.");
    }
    if let Some(row) = catalogs::bare_cr_line(csv.as_bytes()) {
        return fail(row, "csv", catalogs::BARE_CR_MESSAGE);
    }
    let mut lines = csv.strip_prefix('\u{feff}').unwrap_or(csv).lines();
    if lines.next() != Some(HEADER) {
        return fail(
            1,
            "header",
            "Tiêu đề phải là member_code,patient_code,full_name,birth_date",
        );
    }
    let mut people: Vec<Person> = vec![];
    let mut errors = vec![];
    let mut codes = HashSet::new();
    let mut patient_codes = HashSet::new();

    let mut total = 0;
    for (i, line) in lines.enumerate() {
        let row = i + 2;
        if i >= MAX_ROWS {
            return fail(row, "csv", "Chỉ nhận tối đa 500 thành viên mỗi tệp.");
        }
        total += 1;
        let p = match one(row, line, today) {
            Ok(p) => p,
            Err(e) => {
                errors.push(e);
                continue;
            }
        };
        if !codes.insert(p.member_code.clone()) {
            errors.push(issue(row, "member_code", "Trùng mã thành viên trong tệp."));
        }
        if let Some(code) = &p.patient_code
            && !patient_codes.insert(code.clone())
        {
            errors.push(issue(row, "patient_code", "Trùng mã bệnh nhân trong tệp."));
        }
        // Namesakes may only be distinguished by explicit patient identities.
        // Missing DOB cannot disambiguate a same-name entry with a known DOB.
        // Bounded by the 500-row limit, with no lookup outside this one file.
        if people.iter().any(|other| {
            other.search == p.search
                && (other.birth.is_none() || p.birth.is_none() || other.birth == p.birth)
                && (other.patient_code.is_none() || p.patient_code.is_none())
        }) {
            errors.push(issue(
                row,
                "patient_code",
                "Trùng họ tên, ngày sinh thiếu hoặc giống nhau. Đối chiếu và ghi rõ mã bệnh nhân từng người.",
            ));
        }
        people.push(p);
    }
    if total == 0 {
        errors.push(issue(2, "csv", "Danh sách không có thành viên."));
    }
    (people, errors, total)
}

impl Session<'_> {
    async fn ksk_match(
        &self,
        batch_id: i64,
        people: &mut [Person],
        errors: &mut Vec<Value>,
    ) -> Result<()> {
        // One statement resolves explicit identities, ambiguous names and prior
        // members without exposing unrelated patient details to a group clerk.
        let keys: Vec<Value> = people
            .iter()
            .map(|p| {
                json!({"line":p.row,"code":p.member_code,
            "patient":p.patient_code,"search":p.search,"birth":p.birth.map(|d|d.to_string())})
            })
            .collect();
        let rows=self.tx.query("WITH f AS (
              SELECT * FROM jsonb_to_recordset($1) AS x(line int,code text,patient text,search text,birth date))
            SELECT f.line,p.id,
              (p.search_name=f.search AND (f.birth IS NULL OR p.birth_date=f.birth)) IS TRUE matches,
              EXISTS(SELECT 1 FROM v2.patients q WHERE q.search_name=f.search AND
                (f.birth IS NULL OR q.birth_date IS NULL OR q.birth_date=f.birth)) possible,
              EXISTS(SELECT 1 FROM v2.ksk_members m WHERE m.batch_id=$2 AND m.member_code=f.code) duplicate_code,
              EXISTS(SELECT 1 FROM v2.ksk_members m WHERE m.batch_id=$2 AND
                (m.patient_id=p.id OR ((p.id IS NULL OR m.patient_id IS NULL)
                   AND m.search_name=f.search AND (m.birth_date=f.birth OR m.birth_date IS NULL OR f.birth IS NULL)))) duplicate_person
            FROM f LEFT JOIN v2.patients p ON p.code=f.patient ORDER BY f.line",
            &[&Value::Array(keys),&batch_id]).await?;
        if rows.len() != people.len() {
            return Err(Error::Unavailable);
        }
        for (r, p) in rows.iter().zip(people.iter_mut()) {
            if r.get::<_, i32>(0) != p.row as i32 {
                return Err(Error::Unavailable);
            }
            p.patient = r.get(1);
            if r.get::<_, bool>(4) {
                errors.push(issue(
                    p.row,
                    "member_code",
                    "Mã thành viên đã có trong đợt.",
                ));
            }
            if r.get::<_, bool>(5) {
                errors.push(issue(
                    p.row,
                    "patient_code",
                    "Người này đã có trong đợt. Kiểm tra lại danh sách.",
                ));
            }
            if p.patient_code.is_some() && !r.get::<_, bool>(2) {
                errors.push(issue(
                    p.row,
                    "patient_code",
                    "Không tìm thấy mã bệnh nhân hoặc họ tên, ngày sinh không khớp.",
                ));
            } else if p.patient_code.is_none() && r.get::<_, bool>(3) {
                errors.push(issue(
                    p.row,
                    "patient_code",
                    "Có hồ sơ gần trùng. Đối chiếu và nhập mã bệnh nhân, không tự gộp.",
                ));
            }
        }
        Ok(())
    }

    pub(super) async fn ksk_roster(&self, batch: i64, csv: &str, write: bool) -> Result<Value> {
        self.require(Permission::GroupAdmin)?;
        let lock = if write {
            " FOR UPDATE OF b FOR SHARE OF c,co"
        } else {
            ""
        };
        let sql=format!("SELECT b.amount,(v2.clinic_now() AT TIME ZONE 'Asia/Ho_Chi_Minh')::date
             FROM v2.ksk_batches b JOIN v2.ksk_contracts c ON b.contract_id=c.id JOIN v2.ksk_companies co ON c.company_id=co.id
             WHERE b.id=$1 AND c.status='active' AND co.active{lock}");
        let row = self
            .tx
            .query_opt(&sql, &[&batch])
            .await?
            .ok_or_else(|| invalid(STATE))?;
        let amount: i64 = row.get(0);
        let (mut people, mut errors, total) = read(csv, row.get(1));
        if !people.is_empty() {
            self.ksk_match(batch, &mut people, &mut errors).await?;
        }
        if !write {
            let items: Vec<_> = people
                .iter()
                .map(|p| {
                    json!({"member_code":p.member_code,"patient_code":p.patient_code,
                "full_name":p.full_name,"birth_date":p.birth.map(|d|d.to_string())})
                })
                .collect();
            return Ok(json!({"items":items,"errors":errors,"total":total}));
        }
        if !errors.is_empty() {
            return Err(Error::GroupRoster(Value::Array(errors)));
        }
        let count: i64 = self
            .tx
            .query_one(
                "SELECT count(*) FROM v2.ksk_members WHERE batch_id=$1",
                &[&batch],
            )
            .await?
            .get(0);
        Money::from_dong(amount)
            .checked_mul(
                count
                    .checked_add(total as i64)
                    .ok_or_else(|| invalid(AMOUNT))?,
            )
            .map_err(|_| invalid(AMOUNT))?;
        let input:Vec<_>=people.iter().map(|p|json!({"member_code":p.member_code,"patient_id":p.patient,
            "full_name":p.full_name,"search_name":p.search,"birth_date":p.birth.map(|d|d.to_string())})).collect();
        let inserted=self.tx.execute("INSERT INTO v2.ksk_members(batch_id,member_code,patient_id,full_name,search_name,birth_date,amount)
             SELECT $1,member_code,patient_id,full_name,search_name,birth_date,$2 FROM jsonb_to_recordset($3)
             AS x(member_code text,patient_id bigint,full_name text,search_name text,birth_date date)",
            &[&batch,&amount,&Value::Array(input)]).await.map_err(duplicate)?;
        if inserted != total as u64 {
            return Err(Error::Unavailable);
        }
        Ok(json!({"id":batch,"count":inserted}))
    }

    // Use the same active-roster scope as admission. The write path locks the
    // batch and member before looking at the chosen patient, as admission does.
    async fn ksk_unlinked_member(&self, member: i64, write: bool) -> Result<Row> {
        let lock = if write {
            " FOR UPDATE OF b,m FOR SHARE OF c,co"
        } else {
            ""
        };
        let sql = format!(
            "SELECT m.patient_id,m.visit_id,m.search_name,m.birth_date,m.batch_id
             FROM v2.ksk_members m JOIN v2.ksk_batches b ON b.id=m.batch_id
             JOIN v2.ksk_contracts c ON b.contract_id=c.id JOIN v2.ksk_companies co ON c.company_id=co.id
             WHERE m.id=$1 AND c.status='active' AND co.active{lock}"
        );
        let row = self
            .tx
            .query_opt(&sql, &[&member])
            .await?
            .ok_or_else(|| invalid(STATE))?;
        if row.get::<_, Option<i64>>(0).is_some() || row.get::<_, Option<i64>>(1).is_some() {
            return Err(invalid(STATE));
        }
        Ok(row)
    }

    pub(super) async fn ksk_patient_candidates(&self, member: i64) -> Result<Value> {
        self.require(Permission::GroupAdmin)?;
        let row = self.ksk_unlinked_member(member, false).await?;
        let search: &str = row.get(2);
        let birth: Option<Date> = row.get(3);
        let batch: i64 = row.get(4);
        // CSV carries no phone. Use the name + DOB branch of K3 when DOB is
        // known, plus K25's conservative check for missing dates. Expose only
        // K3's masked contact projection, never unrelated patient data.
        let rows = self
            .tx
            .query(
                "SELECT p.id,p.code,p.full_name,p.birth_date,
                    CASE WHEN p.phone IS NOT NULL THEN '***'||right(p.phone,3) END,
                    (($2::date IS NULL OR p.birth_date=$2) IS TRUE AND
                     NOT EXISTS(SELECT 1 FROM v2.ksk_members m
                                WHERE m.batch_id=$3 AND m.patient_id=p.id)) AS linkable
             FROM v2.patients p WHERE p.search_name=$1
               AND ($2::date IS NULL OR p.birth_date IS NULL OR p.birth_date=$2)
             ORDER BY (p.birth_date=$2) DESC NULLS LAST,p.id LIMIT 51",
                &[&search, &birth, &batch],
            )
            .await?;
        let items: Vec<_> = rows
            .iter()
            .take(50)
            .map(|r| {
                json!({"patient_id":r.get::<_,i64>(0),"patient_code":r.get::<_,&str>(1),
                       "full_name":r.get::<_,&str>(2),"birth_date":r.get::<_,Option<Date>>(3).map(|d| d.to_string()),
                       "phone_masked":r.get::<_,Option<&str>>(4),"linkable":r.get::<_,bool>(5)})
            })
            .collect();
        Ok(json!({"items":items,"truncated":rows.len()>50}))
    }

    pub(super) async fn ksk_link_patient(
        &self,
        member: i64,
        patient: i64,
        confirmed: bool,
    ) -> Result<Value> {
        self.require(Permission::GroupAdmin)?;
        if !confirmed {
            return Err(invalid("confirmed"));
        }
        let row = self.ksk_unlinked_member(member, true).await?;
        let search: &str = row.get(2);
        let birth: Option<Date> = row.get(3);
        let batch: i64 = row.get(4);
        let chosen = self
            .tx
            .query_opt(
                "SELECT code FROM v2.patients WHERE id=$1 AND search_name=$2
               AND ($3::date IS NULL OR birth_date=$3) FOR SHARE",
                &[&patient, &search, &birth],
            )
            .await?
            .ok_or_else(|| invalid(STALE))?;
        let code: &str = chosen.get(0);
        let changed = self
            .tx
            .execute(
                "UPDATE v2.ksk_members SET patient_id=$1
             WHERE id=$2 AND patient_id IS NULL AND visit_id IS NULL",
                &[&patient, &member],
            )
            .await
            .map_err(duplicate)?;
        if changed != 1 {
            return Err(invalid(STALE));
        }
        Ok(
            json!({"id":member,"batch_id":batch,"patient_id":patient,"patient_code":code,
                  "previous_patient_id":null,"status":"pending"}),
        )
    }

    pub(super) async fn ksk_admit(&self, member: i64) -> Result<Value> {
        self.require(Permission::GroupAdmin)?;
        let r=self.tx.query_opt("SELECT m.patient_id,m.visit_id,m.full_name,m.search_name,m.birth_date,b.id
           FROM v2.ksk_members m JOIN v2.ksk_batches b ON b.id=m.batch_id
           JOIN v2.ksk_contracts c ON b.contract_id=c.id JOIN v2.ksk_companies co ON c.company_id=co.id
           WHERE m.id=$1 AND c.status='active' AND co.active
           FOR UPDATE OF b,m FOR SHARE OF c,co",&[&member]).await?.ok_or_else(||invalid(STATE))?;
        if r.get::<_, Option<i64>>(1).is_some() {
            return Err(invalid(STATE));
        }
        let search: &str = r.get(3);
        let birth: Option<Date> = r.get(4);
        let patient = match r.get::<_, Option<i64>>(0) {
            Some(id) => {
                self.tx.query_opt("SELECT 1 FROM v2.patients WHERE id=$1 AND search_name=$2 AND ($3::date IS NULL OR birth_date=$3) FOR SHARE",
                    &[&id,&search,&birth]).await?.ok_or_else(||invalid(STALE))?;
                id
            }
            None => {
                // Same name lock as ordinary patient creation/edits. If an
                // identity appeared since preview, never implicitly merge it.
                self.tx
                    .query_one(
                        "SELECT pg_advisory_xact_lock(20261213,hashtext($1))",
                        &[&search],
                    )
                    .await?;
                if self.tx.query_opt("SELECT 1 FROM v2.patients WHERE search_name=$1 AND ($2::date IS NULL OR birth_date IS NULL OR birth_date=$2) LIMIT 1",
                    &[&search,&birth]).await?.is_some(){return Err(invalid("GROUP_PATIENT_MATCH_REQUIRED"));}
                let p = Patient {
                    full_name: r.get(2),
                    birth_date: birth.map(|d| d.to_string()),
                    phone: None,
                    confirm_duplicates: None,
                };
                let created = self.new_patient(p, &member.to_be_bytes()).await?;
                created["id"].as_i64().ok_or(Error::Unavailable)?
            }
        };
        let visit = self.register_group(patient).await?;
        let id = visit["id"].as_i64().ok_or(Error::Unavailable)?;
        let n=self.tx.execute("UPDATE v2.ksk_members SET patient_id=$1,visit_id=$2,admitted_at=v2.clinic_now(),admitted_by=$3
            WHERE id=$4 AND visit_id IS NULL",&[&patient,&id,&self.user.id,&member]).await.map_err(duplicate)?;
        if n != 1 {
            return Err(invalid(STALE));
        }
        Ok(json!({"id":member,"visit_id":id,"patient_id":patient,"batch_id":r.get::<_,i64>(5)}))
    }
}
