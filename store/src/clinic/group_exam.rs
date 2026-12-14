//! K25: a contract freezes a package once. A batch and its admissions refer
//! to that exact snapshot, not the mutable package. Commands run in the same
//! authenticated transaction as the replay receipt and both audit records.
use super::{group_exam_money as finance, *};
use domain::{
    Money,
    clinic::{clean, compact_phone, date, search_key},
};
use std::collections::HashSet;
use time::Date;
use tokio_postgres::{Row, error::SqlState};

mod list;
mod roster;
mod settlement;

const STATE: &str = "GROUP_STATE";
const STALE: &str = "GROUP_STALE";
const AMOUNT: &str = "GROUP_AMOUNT";
const MISSING: &str = "GROUP_NOT_FOUND";
fn invalid(field: &'static str) -> Error {
    Error::GroupExam(field)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Company {
    id: Option<i64>,
    version: Option<i64>,
    code: String,
    name: String,
    tax_code: Option<String>,
    address: Option<String>,
    contact: Option<String>,
    phone: Option<String>,
    email: Option<String>,
    active: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    code: String,
    name: String,
    price: i64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    id: Option<i64>,
    version: Option<i64>,
    code: String,
    name: String,
    active: bool,
    items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Contract {
    company_id: i64,
    package_id: i64,
    package_version: i64,
    number: String,
    signed_on: String,
    valid_from: String,
    valid_to: String,
    value: i64,
    terms: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields, tag = "action", rename_all = "snake_case")]
pub enum Command {
    Company(Company),
    Contract(Contract),
    Transition {
        id: i64,
        version: i64,
        status: String,
    },
    Package(Package),
    Batch {
        contract_id: i64,
        name: String,
        exam_date: String,
    },
    Import {
        batch_id: i64,
        csv: String,
    },
    Admit {
        member_id: i64,
    },
    LinkPatient {
        member_id: i64,
        patient_id: i64,
        confirmed: bool,
    },
    Pay(finance::Pay),
    Adjust(finance::Adjust),
    ConfirmSettlement {
        contract_id: i64,
        source_version: String,
    },
}
impl Command {
    pub(super) fn policy(&self) -> (&'static str, Permission) {
        match self {
            Self::Company(_) => ("ksk.company", Permission::GroupAdmin),
            Self::Contract(_) => ("ksk.contract", Permission::GroupAdmin),
            Self::Transition { .. } => ("ksk.transition", Permission::GroupAdmin),
            Self::Package(_) => ("ksk.package", Permission::GroupAdmin),
            Self::Batch { .. } => ("ksk.batch", Permission::GroupAdmin),
            Self::Import { .. } => ("ksk.import", Permission::GroupAdmin),
            Self::Admit { .. } => ("ksk.admit", Permission::GroupAdmin),
            Self::LinkPatient { .. } => ("ksk.link_patient", Permission::GroupAdmin),
            Self::Pay(_) => ("ksk.pay", Permission::GroupCollect),
            Self::Adjust(_) => ("ksk.adjust", Permission::GroupAdjust),
            Self::ConfirmSettlement { .. } => ("ksk.confirm_settlement", Permission::GroupAdjust),
        }
    }
}

fn text(input: &str, field: &'static str, max: usize) -> Result<String> {
    let v = clean(input);
    if v.is_empty() || v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(invalid(field));
    }
    Ok(v)
}
fn optional(input: Option<String>, field: &'static str, max: usize) -> Result<Option<String>> {
    input
        .filter(|v| !clean(v).is_empty())
        .map(|v| text(&v, field, max))
        .transpose()
}
fn identifier(input: &str) -> Result<String> {
    let v = input.trim().to_ascii_uppercase();
    if !(1..=32).contains(&v.len())
        || !v
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid("code"));
    }
    Ok(v)
}
fn day(input: &str, field: &'static str) -> Result<Date> {
    date(input)
        .filter(|d| (1900..=9999).contains(&d.year()))
        .ok_or_else(|| invalid(field))
}
fn duplicate(e: tokio_postgres::Error) -> Error {
    if e.code() == Some(&SqlState::UNIQUE_VIOLATION) {
        invalid("GROUP_DUPLICATE")
    } else {
        e.into()
    }
}
fn changed(row: Option<Row>) -> Result<Value> {
    let r = row.ok_or_else(|| invalid(STALE))?;
    Ok(json!({"id":r.get::<_,i64>("id"),"version":r.get::<_,i64>("version")}))
}
impl Session<'_> {
    pub async fn group_exam_command(&self, key: &str, body: Value) -> Result<Value> {
        self.require(Permission::GroupExam)?;
        let op = serde_json::from_value(body).map_err(|_| invalid("data"))?;
        self.create_record(key, Creation::Group(op)).await
    }

    pub(super) async fn ksk_change(&self, c: Command) -> Result<Value> {
        let (action, permission) = c.policy();
        self.require(permission)?;
        let result = match c {
            Command::Company(x) => self.ksk_company(x).await?,
            Command::Package(x) => self.ksk_package(x).await?,
            Command::Contract(x) => self.ksk_contract(x).await?,
            Command::Transition {
                id,
                version,
                status,
            } => self.ksk_transition(id, version, status).await?,
            Command::Batch {
                contract_id,
                name,
                exam_date,
            } => self.ksk_batch(contract_id, name, exam_date).await?,
            Command::Import { batch_id, csv } => self.ksk_roster(batch_id, &csv, true).await?,
            Command::Admit { member_id } => {
                self.enter_ledger().await?;
                self.ksk_admit(member_id).await?
            }
            Command::LinkPatient {
                member_id,
                patient_id,
                confirmed,
            } => {
                self.ksk_link_patient(member_id, patient_id, confirmed)
                    .await?
            }
            Command::Pay(x) => return self.ksk_pay(x).await,
            Command::Adjust(x) => return self.ksk_adjust(x).await,
            Command::ConfirmSettlement {
                contract_id,
                source_version,
            } => {
                return self
                    .ksk_confirm_settlement(contract_id, &source_version)
                    .await;
            }
        };
        let id = result["id"].as_i64().ok_or(Error::Unavailable)?;
        self.tx
            .execute(
                "INSERT INTO v2.ksk_events(actor_id,action,entity_id,details) VALUES($1,$2,$3,$4)",
                &[&self.user.id, &action, &id, &result],
            )
            .await?;
        let patient = (action == "ksk.link_patient")
            .then(|| result["patient_id"].as_i64())
            .flatten();
        self.log_clinic(action, patient, result["visit_id"].as_i64())
            .await?;
        Ok(result)
    }

    async fn ksk_company(&self, c: Company) -> Result<Value> {
        let code = identifier(&c.code)?;
        let name = text(&c.name, "name", 180)?;
        let address = optional(c.address, "address", 300)?;
        let contact = optional(c.contact, "contact", 120)?;
        let tax = optional(c.tax_code, "tax_code", 14)?.map(|s| {
            if s.len() == 14 && s.as_bytes()[10] == b'-' {
                s.replacen('-', "", 1)
            } else {
                s
            }
        });
        if tax
            .as_ref()
            .is_some_and(|s| !matches!(s.len(), 10 | 13) || !s.bytes().all(|b| b.is_ascii_digit()))
        {
            return Err(invalid("tax_code"));
        }
        let phone = optional(c.phone, "phone", 40)?
            .map(|s| compact_phone(&s).ok_or_else(|| invalid("phone")))
            .transpose()?;
        let email = optional(c.email, "email", 254)?;
        if let Some(v) = &email {
            let (local, domain) = v.split_once('@').ok_or_else(|| invalid("email"))?;
            if local.is_empty()
                || !domain.contains('.')
                || domain.contains('@')
                || domain.starts_with('.')
                || domain.ends_with('.')
                || v.contains("..")
                || v.contains(char::is_whitespace)
            {
                return Err(invalid("email"));
            }
        }
        let search = search_key(&format!(
            "{code} {name} {}",
            tax.as_deref().unwrap_or_default()
        ));
        let params: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[
            &code, &name, &tax, &address, &contact, &phone, &email, &c.active, &search,
        ];
        let row=match(c.id,c.version){
            (None,None)=>self.tx.query_opt("INSERT INTO v2.ksk_companies(code,name,tax_code,address,contact,phone,email,active,search)
                VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9) RETURNING id,version",params).await,
            (Some(id),Some(version))=>{
                let mut p=params.to_vec();p.extend([&id as &(dyn tokio_postgres::types::ToSql+Sync),&version]);
                self.tx.query_opt("UPDATE v2.ksk_companies SET code=$1,name=$2,tax_code=$3,address=$4,contact=$5,phone=$6,email=$7,active=$8,search=$9,version=version+1
                 WHERE id=$10 AND version=$11 RETURNING id,version",&p).await
            }
            _=>return Err(invalid("version")),
        }.map_err(duplicate)?;
        let mut out = changed(row)?;
        out["active"] = json!(c.active);
        Ok(out)
    }

    async fn ksk_package(&self, mut p: Package) -> Result<Value> {
        let code = identifier(&p.code)?;
        let name = text(&p.name, "name", 180)?;
        if !(1..=100).contains(&p.items.len()) {
            return Err(invalid("items"));
        }
        let mut codes = HashSet::new();
        let mut sum = Money::zero();
        for item in &mut p.items {
            item.code = identifier(&item.code)?;
            item.name = text(&item.name, "items", 120)?;
            if !codes.insert(item.code.clone()) {
                return Err(invalid("GROUP_DUPLICATE"));
            }
            if item.price <= 0 {
                return Err(invalid(AMOUNT));
            }
            sum = sum
                .checked_add(Money::from_dong(item.price))
                .map_err(|_| invalid(AMOUNT))?;
        }
        let amount = sum.dong();
        let search = search_key(&format!("{code} {name}"));
        let items = json!(p.items);
        let row=match(p.id,p.version){
            (None,None)=>self.tx.query_opt("INSERT INTO v2.ksk_packages(code,name,items,amount,active,search)
                VALUES($1,$2,$3,$4,$5,$6) RETURNING id,version",&[&code,&name,&items,&amount,&p.active,&search]).await,
            (Some(id),Some(version))=>self.tx.query_opt("UPDATE v2.ksk_packages SET code=$1,name=$2,items=$3,amount=$4,active=$5,search=$6,version=version+1
                 WHERE id=$7 AND version=$8 RETURNING id,version",&[&code,&name,&items,&amount,&p.active,&search,&id,&version]).await,
            _=>return Err(invalid("version")),
        }.map_err(duplicate)?;
        let mut out = changed(row)?;
        out["amount"] = json!(amount);
        out["active"] = json!(p.active);
        Ok(out)
    }

    async fn ksk_contract(&self, c: Contract) -> Result<Value> {
        let number = text(&c.number, "number", 64)?.to_uppercase();
        if number.chars().count() > 64 {
            return Err(invalid("number"));
        }
        let signed = day(&c.signed_on, "signed_on")?;
        let from = day(&c.valid_from, "valid_from")?;
        let to = day(&c.valid_to, "valid_to")?;
        if signed > from || from > to {
            return Err(invalid("valid_from"));
        }
        if c.value <= 0 {
            return Err(invalid("value"));
        }
        let terms = optional(c.terms, "terms", 500)?;
        self.tx
            .query_opt(
                "SELECT 1 FROM v2.ksk_companies WHERE id=$1 AND active FOR SHARE",
                &[&c.company_id],
            )
            .await?
            .ok_or_else(|| invalid(STATE))?;
        let package=self.tx.query_opt("SELECT version,amount,jsonb_build_object('code',code,'name',name,'items',items) FROM v2.ksk_packages WHERE id=$1 AND active FOR SHARE",&[&c.package_id]).await?.ok_or_else(||invalid(STATE))?;
        if package.get::<_, i64>(0) != c.package_version {
            return Err(invalid(STALE));
        }
        let amount: i64 = package.get(1);
        let snapshot: Value = package.get(2);
        let r=self.tx.query_opt("INSERT INTO v2.ksk_contracts(company_id,package_id,package_version,number,signed_on,valid_from,valid_to,value,terms,snapshot,amount)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) RETURNING id,version",
            &[&c.company_id,&c.package_id,&c.package_version,&number,&signed,&from,&to,&c.value,&terms,&snapshot,&amount]).await.map_err(duplicate)?;
        let mut out = changed(r)?;
        out["status"] = json!("draft");
        out["amount"] = json!(amount);
        Ok(out)
    }

    async fn ksk_transition(&self, id: i64, version: i64, status: String) -> Result<Value> {
        let r=self.tx.query_opt("SELECT c.status,c.version,co.active FROM v2.ksk_contracts c JOIN v2.ksk_companies co ON co.id=c.company_id WHERE c.id=$1 FOR UPDATE OF c FOR SHARE OF co",&[&id]).await?.ok_or_else(||invalid(MISSING))?;
        if version != r.get::<_, i64>(1) {
            return Err(invalid(STALE));
        }
        let from: &str = r.get(0);
        match (from, status.as_str()) {
            ("draft", "active") if r.get::<_, bool>(2) => {}
            ("draft", "cancelled") | ("active", "closed") => {}
            _ => return Err(invalid(STATE)),
        }
        let r=self.tx.query_opt("UPDATE v2.ksk_contracts SET status=$1,version=version+1 WHERE id=$2 RETURNING id,version",&[&status,&id]).await?;
        let mut out = changed(r)?;
        out["previous_status"] = json!(from);
        out["status"] = json!(status);
        Ok(out)
    }

    async fn ksk_batch(&self, contract: i64, name: String, exam_date: String) -> Result<Value> {
        let name = text(&name, "name", 180)?;
        let d = day(&exam_date, "exam_date")?;
        let row=self.tx.query_opt("SELECT c.amount FROM v2.ksk_contracts c JOIN v2.ksk_companies co ON c.company_id=co.id
           WHERE c.id=$1 AND c.status='active' AND co.active AND $2 BETWEEN c.valid_from AND c.valid_to FOR SHARE OF c,co", &[&contract,&d]).await?.ok_or_else(||invalid(STATE))?;
        let amount: i64 = row.get(0);
        let id:i64=self.tx.query_one("INSERT INTO v2.ksk_batches(contract_id,name,exam_date,amount) VALUES($1,$2,$3,$4) RETURNING id", &[&contract,&name,&d,&amount]).await.map_err(duplicate)?.get(0);
        Ok(json!({"id":id,"contract_id":contract,"version":1,"amount":amount}))
    }
}
