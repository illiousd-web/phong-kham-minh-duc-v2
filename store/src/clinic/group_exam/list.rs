//! Non-mutating group queries are POSTs: names/codes stay out of request URLs.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    company_id: Option<i64>,
    contract_id: Option<i64>,
    batch_id: Option<i64>,
    status: Option<String>,
    from: Option<String>,
    to: Option<String>,
    q: Option<String>,
    offset: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "action", rename_all = "snake_case")]
enum Query {
    Companies(Filter),
    Contracts(Filter),
    Packages(Filter),
    Batches(Filter),
    Members(Filter),
    Record { member_id: i64, visit_id: i64 },
    Preview { batch_id: i64, csv: String },
    PatientCandidates { member_id: i64 },
    Balance(finance::Balance),
    Settlement { contract_id: i64 },
}

// Only these closed projections are used to construct SQL. Query parameters
// are always bound. Member identity is never resolved by patient code alone.
const MEMBERS:&str="
    SELECT m.id,m.member_code,m.batch_id,m.full_name,m.birth_date,m.patient_id,p.code AS patient_code,
           m.visit_id, v.status AS visit_status,co.name company_name,c.company_id,c.number contract_number,
           c.id contract_id,b.name batch_name,b.exam_date,c.snapshot->>'name' package_name,
           CASE WHEN m.visit_id IS NULL THEN 'pending' ELSE 'admitted' END status
    FROM v2.ksk_members m JOIN v2.ksk_batches b ON b.id=m.batch_id
    JOIN v2.ksk_contracts c ON c.id=b.contract_id JOIN v2.ksk_companies co ON co.id=c.company_id
    LEFT JOIN v2.patients p ON p.id=m.patient_id LEFT JOIN v2.visits v ON v.id=m.visit_id
";

impl Session<'_> {
    pub async fn group_exam_query(&self, body: Value) -> Result<Value> {
        self.require(Permission::GroupExam)?;
        let admin = Permission::GroupAdmin.allows(&self.user.roles);
        let query: Query = serde_json::from_value(body).map_err(|_| invalid("data"))?;
        let (f,sql)=match query {
            Query::Balance(x)=>return self.ksk_balance(x).await,
            Query::Settlement { contract_id }=>return self.ksk_contract_settlement(contract_id).await,
            Query::PatientCandidates { member_id } => return self.ksk_patient_candidates(member_id).await,
            Query::Companies(f)=>(f,"SELECT co.id,co.code,co.name,co.version,co.active,
                CASE WHEN a.admin THEN co.tax_code END tax_code, CASE WHEN a.admin THEN co.address END address,
                CASE WHEN a.admin THEN co.contact END contact, CASE WHEN a.admin THEN co.phone END phone,
                CASE WHEN a.admin THEN co.email END email FROM v2.ksk_companies co CROSS JOIN args a
                WHERE (a.status IS NULL OR a.status=CASE WHEN co.active THEN 'active' ELSE 'inactive' END)
                AND (a.company_id IS NULL OR co.id=a.company_id) AND strpos(co.search,a.q)>0"),
            Query::Contracts(f)=>(f,"SELECT c.id,c.version,c.company_id,co.name company_name,c.number,c.signed_on,
                c.valid_from,c.valid_to,c.status,c.package_id,c.package_version,c.snapshot->>'name' package_name,
                CASE WHEN a.admin THEN c.snapshot->'items' END items,
                CASE WHEN a.admin THEN c.terms END terms, c.amount,c.value
                FROM v2.ksk_contracts c JOIN v2.ksk_companies co ON co.id=c.company_id CROSS JOIN args a
                WHERE (a.status IS NULL OR c.status=a.status) AND (a.company_id IS NULL OR c.company_id=a.company_id)
                AND (a.contract_id IS NULL OR a.contract_id=c.id) AND (a.start IS NULL OR c.valid_to>=a.start)
                AND (a.finish IS NULL OR c.valid_from<=a.finish)
                AND (strpos(co.search,a.q)>0 OR strpos(c.number,a.raw)>0)"),
            Query::Batches(f)=>(f,"SELECT b.id,b.contract_id,b.name,b.exam_date,b.amount,c.number contract_number,
                co.id company_id,co.name company_name,c.status,c.snapshot->>'name' package_name
                FROM v2.ksk_batches b JOIN v2.ksk_contracts c ON c.id=b.contract_id
                JOIN v2.ksk_companies co ON co.id=c.company_id CROSS JOIN args a
                WHERE (a.company_id IS NULL OR c.company_id=a.company_id) AND (a.contract_id IS NULL OR b.contract_id=a.contract_id)
                AND (a.batch_id IS NULL OR b.id=a.batch_id) AND (a.start IS NULL OR b.exam_date>=a.start)
                AND (a.finish IS NULL OR b.exam_date<=a.finish) AND (a.status IS NULL OR c.status=a.status)
                AND (strpos(co.search,a.q)>0 OR strpos(c.number,a.raw)>0 OR strpos(upper(b.name),a.raw)>0)"),
            _ if !admin=>return Err(Error::Forbidden),
            Query::Packages(f)=>(f,"SELECT p.id,p.code,p.name,p.version,p.active,p.amount,p.items
                FROM v2.ksk_packages p CROSS JOIN args a
                WHERE (a.status IS NULL OR a.status=CASE WHEN p.active THEN 'active' ELSE 'inactive' END) AND strpos(p.search,a.q)>0"),
            Query::Members(f)=>(f,""),
            Query::Record{member_id,visit_id}=>{
                let sql=format!("SELECT to_jsonb(x) FROM ({MEMBERS} WHERE m.id=$1 AND m.visit_id=$2) x");
                return self.tx.query_opt(&sql,&[&member_id,&visit_id]).await?.map(|r|r.get(0)).ok_or_else(||invalid(MISSING));
            }
            Query::Preview{batch_id,csv}=>return self.ksk_roster(batch_id,&csv,false).await,
        };
        let member_sql=format!("{MEMBERS} CROSS JOIN args a
                WHERE (a.company_id IS NULL OR c.company_id=a.company_id) AND (a.contract_id IS NULL OR c.id=a.contract_id)
                AND (a.batch_id IS NULL OR b.id=a.batch_id) AND (a.start IS NULL OR b.exam_date>=a.start)
                AND (a.finish IS NULL OR b.exam_date<=a.finish)
                AND (a.status IS NULL OR a.status=CASE WHEN m.visit_id IS NULL THEN 'pending' ELSE 'admitted' END)
                AND (strpos(m.search_name,a.q)>0 OR strpos(m.member_code,a.raw)>0 OR strpos(p.code,a.raw)>0)");
        let projection = if sql.is_empty() { &member_sql } else { sql };
        let start = f.from.map(|s| day(&s, "from")).transpose()?;
        let finish = f.to.map(|s| day(&s, "to")).transpose()?;
        if let (Some(a), Some(b)) = (start, finish)
            && a > b
        {
            return Err(invalid("to"));
        }
        let q = optional(f.q, "q", 120)?.unwrap_or_default();
        let status = optional(f.status, "status", 32)?;
        let limit = page_size(f.limit)?;
        let offset = f.offset.unwrap_or_default();
        if !(0..=i64::MAX - 101).contains(&offset) {
            return Err(invalid("offset"));
        }
        let statement=format!("WITH args AS (SELECT $1::bigint company_id,$2::bigint contract_id,$3::bigint batch_id,
            $4::date AS start,$5::date AS finish,$6::text status,$7::text q,$8::text raw,$9::boolean AS admin)
            SELECT to_jsonb(x) FROM ({projection}) x ORDER BY x.id DESC LIMIT $10 OFFSET $11");
        let rows = self
            .tx
            .query(
                &statement,
                &[
                    &f.company_id,
                    &f.contract_id,
                    &f.batch_id,
                    &start,
                    &finish,
                    &status,
                    &search_key(&q),
                    &q.to_uppercase(),
                    &admin,
                    &(limit + 1),
                    &offset,
                ],
            )
            .await?;
        let next = (rows.len() > limit as usize).then_some(offset + limit);
        let items: Vec<Value> = rows.iter().take(limit as usize).map(|r| r.get(0)).collect();
        Ok(json!({"items":items,"next":next}))
    }
}
