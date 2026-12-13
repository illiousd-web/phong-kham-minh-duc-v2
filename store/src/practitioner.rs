//! Administrative metadata only. It does not grant privileges or change already issued documents.
use crate::auth::{Error, Permission, Result, Session};
use domain::clinic::clean;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

const SCOPES: [&str; 10] = [
    "Nội",
    "Ngoại",
    "Sản phụ khoa",
    "Mắt",
    "Tai mũi họng",
    "Răng hàm mặt",
    "Da liễu",
    "Tâm thần",
    "Chẩn đoán hình ảnh",
    "Xét nghiệm",
];

fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Filter {
    pub user_id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    user_id: i64,
    version: i64,
    #[serde(default, deserialize_with = "present")]
    print_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    professional_title: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    license_number: Option<Option<String>>,
    #[serde(default, deserialize_with = "present")]
    scopes: Option<Vec<String>>,
}

#[derive(Default, PartialEq, Eq)]
struct Profile {
    version: i64,
    print_name: Option<String>,
    title: Option<String>,
    license: Option<String>,
    scopes: Vec<String>,
}

impl Profile {
    fn reply(&self, id: i64) -> Value {
        json!({
            "user_id":id,"version":self.version,"print_name":self.print_name,
            "professional_title":self.title,"license_number":self.license,
            "scopes":self.scopes,"allowed_scopes":SCOPES
        })
    }
}

fn field(
    next: Option<Option<String>>,
    prev: Option<String>,
    name: &'static str,
    limit: usize,
) -> Result<Option<String>> {
    let Some(value) = next else { return Ok(prev) };
    let Some(value) = value else { return Ok(None) };
    if value.chars().any(char::is_control) {
        return Err(Error::AdministrativeField(name));
    }
    let value = clean(&value);
    if value.is_empty() {
        return Ok(None);
    }
    if !domain::billing::receipt_text(&value, limit) {
        return Err(Error::AdministrativeField(name));
    }
    Ok(Some(value))
}

impl Session<'_> {
    async fn practitioner_data(&self, id: i64) -> Result<Profile> {
        if id <= 0 {
            return Err(Error::AdministrativeField("user_id"));
        }
        let row = self.tx.query_opt(
            "SELECT p.version,p.print_name,p.professional_title,p.license_number,p.scopes
               FROM v2.users u LEFT JOIN LATERAL (
                   SELECT * FROM v2.practitioner_profiles WHERE user_id=u.id ORDER BY version DESC LIMIT 1
               ) p ON true WHERE u.id=$1",
            &[&id],
        ).await?.ok_or(Error::NotFound)?;
        let Some(version) = row.try_get::<_, Option<i64>>(0)? else {
            return Ok(Profile::default());
        };
        Ok(Profile {
            version,
            print_name: row.try_get(1)?,
            title: row.try_get(2)?,
            license: row.try_get(3)?,
            scopes: row.try_get(4)?,
        })
    }

    pub async fn practitioner(&self, query: Filter) -> Result<Value> {
        if !Permission::Admin.allows(&self.user.roles) {
            return Err(Error::Forbidden);
        }
        Ok(self
            .practitioner_data(query.user_id)
            .await?
            .reply(query.user_id))
    }

    pub async fn save_practitioner(&self, p: Patch) -> Result<Value> {
        if !Permission::Admin.allows(&self.user.roles) {
            return Err(Error::Forbidden);
        }
        if p.user_id <= 0
            || p.version < 0
            || (p.print_name.is_none()
                && p.professional_title.is_none()
                && p.license_number.is_none()
                && p.scopes.is_none())
        {
            return Err(Error::AdministrativeField("profile"));
        }
        // Use a separate namespace rather than locking an unrelated account row;
        // two administrators editing one profile serialize, not two user actions.
        self.tx
            .query_one(
                "SELECT pg_advisory_xact_lock(20261219,pg_catalog.hashtext($1::bigint::text))",
                &[&p.user_id],
            )
            .await?;
        let old = self.practitioner_data(p.user_id).await?;
        if old.version != p.version {
            return Err(Error::Stale);
        }
        let mut scopes = p.scopes.unwrap_or_else(|| old.scopes.clone());
        if scopes.len() > SCOPES.len()
            || scopes.iter().any(|scope| !SCOPES.contains(&scope.as_str()))
        {
            return Err(Error::AdministrativeField("scopes"));
        }
        scopes.sort_unstable();
        scopes.dedup();
        let mut next = Profile {
            version: old.version,
            print_name: field(p.print_name, old.print_name.clone(), "print_name", 180)?,
            title: field(
                p.professional_title,
                old.title.clone(),
                "professional_title",
                80,
            )?,
            license: field(p.license_number, old.license.clone(), "license_number", 100)?,
            scopes,
        };
        if next == old {
            return Ok(next.reply(p.user_id));
        }
        next.version = next.version.checked_add(1).ok_or(Error::Stale)?;
        self.tx
            .execute(
                "INSERT INTO v2.practitioner_profiles
                 (user_id,version,print_name,professional_title,license_number,scopes,actor_id)
             VALUES ($1,$2,$3,$4,$5,$6,$7)",
                &[
                    &p.user_id,
                    &next.version,
                    &next.print_name,
                    &next.title,
                    &next.license,
                    &next.scopes,
                    &self.user.id,
                ],
            )
            .await?;
        self.tx
            .execute(
                "INSERT INTO v2.audit_log(actor_id,action,target_id)
             VALUES ($1,'practitioner.update',$2)",
                &[&self.user.id, &p.user_id],
            )
            .await?;
        Ok(next.reply(p.user_id))
    }
}
