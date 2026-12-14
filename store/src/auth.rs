//! Authentication and user mutations. Lock users before updating their sessions.
mod commit_gate;
use argon2::{
    Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version,
    password_hash::SaltString,
};
pub use commit_gate::{CommitGate, CommitTicket};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::sync::Semaphore;
use tokio_postgres::{Client, Transaction, error::SqlState};

#[derive(Debug, PartialEq)]
pub enum Error {
    Catalog {
        code: &'static str,
        field: &'static str,
        line: Option<usize>,
    },
    Invalid,
    Field(&'static str),
    AdministrativeField(&'static str),
    AppointmentField(&'static str),
    GroupExam(&'static str),
    GroupRoster(serde_json::Value),
    AppointmentMissing,
    AppointmentDuplicate,
    AppointmentState,
    SettlementClosed,
    SettlementNotEnded,
    SettlementCheck,
    SettlementLimit,
    SettlementState,
    SettlementDay,
    SettlementReason,
    SettlementAmount(&'static str),
    SettlementReference(&'static str),
    SaleRxLocked,
    SaleLine {
        drug_code: String,
        field: &'static str,
        code: &'static str,
    },
    StockInvalid(&'static str),
    ControlledUnconfigured,
    ControlledLimit,
    ControlledReconfirm,
    ControlledIdentityInStock,
    StockShortage,
    StockStale,
    StockDuplicate,
    StockUnit,
    StockUnverified,
    StockReversed,
    ExamLocked,
    LabSelfApprove,
    Imaging(&'static str),
    Print(&'static str),
    LabNotPerformed,
    BillReason,
    BillTransaction,
    TransferDuplicate,
    BillAmount,
    BillFullAmount,
    BillService,
    BillLocked,
    BillCheck,
    BillPrintReplay,
    MissingRecord,
    Stale,
    ActiveVisit(serde_json::Value),
    DuplicatePatients {
        candidates: Vec<serde_json::Value>,
        confirmation: Option<String>,
    },
    CancelReason,
    MissingCancelReason,
    MissingTransferReason,
    NotVisitOwner,
    WrongTransition,
    KeyRequired,
    KeyConflict,
    AllergyDetails,
    RxExamRequired,
    RxLine {
        line: usize,
        field: &'static str,
        code: &'static str,
    },
    RxOverrideReason,
    RxAllergy {
        outcome: &'static str,
        warning: serde_json::Value,
    },
    Conflict,
    Login,
    NotImplemented,
    Unauthorized,
    Forbidden,
    NotFound,
    IntegrityFailed,
    Unavailable,
}
pub type Result<T> = std::result::Result<T, Error>;
impl From<tokio_postgres::Error> for Error {
    fn from(e: tokio_postgres::Error) -> Self {
        match e.code() {
            Some(code) if code.code() == "MD016" => Self::SettlementClosed,
            Some(code) if code.code() == "MD017" => Self::SettlementCheck,
            Some(code) if code.code() == "MD024" => Self::ControlledUnconfigured,
            Some(code) if code.code() == "MD025" => Self::ControlledLimit,
            Some(code) if code.code() == "MD026" => Self::ControlledReconfirm,
            Some(code) if code.code() == "MD027" => Self::ControlledIdentityInStock,
            Some(&SqlState::UNIQUE_VIOLATION) => Self::Conflict,
            Some(&SqlState::CHECK_VIOLATION | &SqlState::FOREIGN_KEY_VIOLATION) => Self::Invalid,
            _ => Self::Unavailable,
        }
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| Error::Unavailable)?;
    Ok(bytes)
}

// Keep memory-hard work off the async executor and bound concurrent allocations.
async fn password_work<T: Send + 'static>(
    work: impl FnOnce(Argon2<'static>) -> Result<T> + Send + 'static,
) -> Result<T> {
    static SLOTS: Semaphore = Semaphore::const_new(2);
    let slot = SLOTS.acquire().await.map_err(|_| Error::Unavailable)?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        let params = Params::new(19456, 2, 1, Some(32)).map_err(|_| Error::Unavailable)?;
        work(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
    })
    .await
    .map_err(|_| Error::Unavailable)?
}

async fn hash(password: String) -> Result<String> {
    if password.chars().count() < 12 || password.len() > 256 || password.trim().is_empty() {
        return Err(Error::Invalid);
    }
    password_work(move |a| {
        let salt = SaltString::encode_b64(&random::<16>()?).map_err(|_| Error::Unavailable)?;
        a.hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|_| Error::Unavailable)
    })
    .await
}

async fn verify(password: String, stored: Option<String>) -> Result<bool> {
    password_work(move |a| {
        if let Some(phc) = stored {
            let parsed = PasswordHash::new(&phc).map_err(|_| Error::Unavailable)?;
            return Ok(a.verify_password(password.as_bytes(), &parsed).is_ok());
        }
        // Unknown usernames still incur a full Argon2id computation.
        a.hash_password_into(password.as_bytes(), &random::<16>()?, &mut [0; 32])
            .map_err(|_| Error::Unavailable)?;
        Ok(false)
    })
    .await
}

async fn audit(
    tx: &Transaction<'_>,
    actor: Option<i64>,
    event: &'static str,
    target: Option<i64>,
) -> Result<()> {
    tx.execute(
        "INSERT INTO v2.audit_log(actor_id, action, target_id) VALUES ($1,$2,$3)",
        &[&actor, &event, &target],
    )
    .await?;
    Ok(())
}

async fn assign(tx: &Transaction<'_>, id: i64, roles: &[String]) -> Result<()> {
    if roles.is_empty() {
        return Err(Error::Invalid);
    }
    tx.execute("DELETE FROM v2.user_roles WHERE user_id=$1", &[&id])
        .await?;
    tx.execute(
        "INSERT INTO v2.user_roles(user_id,role_code) SELECT $1, unnest($2::text[])",
        &[&id, &roles],
    )
    .await?;
    Ok(())
}

async fn insert(
    tx: &Transaction<'_>,
    username: &str,
    name: &str,
    password: String,
    roles: &[String],
) -> Result<i64> {
    let digest = hash(password).await?;
    let id = tx
        .query_one(
            "INSERT INTO v2.users(username,display_name,password_hash)
         VALUES ($1,$2,$3) RETURNING id",
            &[&username, &name, &digest],
        )
        .await?
        .get(0);
    assign(tx, id, roles).await?;
    Ok(id)
}

pub async fn bootstrap(client: &mut Client, username: &str, password: String) -> Result<()> {
    let tx = client.transaction().await?;
    tx.batch_execute("LOCK TABLE v2.users IN SHARE ROW EXCLUSIVE MODE")
        .await?;
    if tx
        .query_opt("SELECT 1 FROM v2.users LIMIT 1", &[])
        .await?
        .is_some()
    {
        return Err(Error::Conflict);
    }
    let id = insert(&tx, username, username, password, &["admin".into()]).await?;
    audit(&tx, Some(id), "bootstrap", Some(id)).await?;
    tx.commit().await?;
    Ok(())
}

async fn revoke(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("DELETE FROM v2.sessions WHERE user_id=$1", &[&id])
        .await?;
    Ok(())
}

pub async fn login(client: &mut Client, username: &str, password: String) -> Result<String> {
    login_request(client, username, password, None).await
}

pub async fn login_request(
    client: &mut Client,
    username: &str,
    password: String,
    ticket: Option<CommitTicket>,
) -> Result<String> {
    let tx = client.transaction().await?;
    let row = tx
        .query_opt(
            "SELECT id, password_hash, failures,
                locked OR COALESCE(locked_until > clock_timestamp(),false)
           FROM v2.users WHERE username=$1 FOR UPDATE",
            &[&username],
        )
        .await?;
    let valid = verify(password, row.as_ref().map(|r| r.get(1))).await?;
    let Some(row) = row else {
        audit(&tx, None, "login.failed", None).await?;
        commit_gate::commit(tx, ticket.as_ref(), false).await?;
        return Err(Error::Login);
    };
    let id: i64 = row.get(0);
    let locked: bool = row.get(3);
    if !valid || locked {
        let mut event = "login.failed";
        if !locked {
            if row.get::<_, i32>(2) == 4 {
                tx.execute(
                    "UPDATE v2.users SET failures=0,
                     locked_until=clock_timestamp()+interval '15 minutes' WHERE id=$1",
                    &[&id],
                )
                .await?;
                revoke(&tx, id).await?;
                event = "login.locked";
            } else {
                tx.execute(
                    "UPDATE v2.users SET failures=failures+1 WHERE id=$1",
                    &[&id],
                )
                .await?;
            }
        }
        audit(&tx, None, event, Some(id)).await?;
        commit_gate::commit(tx, ticket.as_ref(), false).await?;
        return Err(Error::Login);
    }
    let token = hex::encode(random::<32>()?);
    let digest = Sha256::digest(token.as_bytes());
    tx.execute(
        "UPDATE v2.users SET failures=0,locked_until=NULL WHERE id=$1",
        &[&id],
    )
    .await?;
    tx.execute(
        "INSERT INTO v2.sessions(user_id,token_hash) VALUES ($1,$2)",
        &[&id, &&digest[..]],
    )
    .await?;
    audit(&tx, Some(id), "login", Some(id)).await?;
    commit_gate::commit(tx, ticket.as_ref(), false).await?;
    Ok(token)
}

pub struct User {
    pub id: i64,
    pub username: String,
    pub display_name: String,
    pub locked: bool,
    pub roles: Vec<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Permission {
    ManageAppointments,
    GroupExam,
    GroupAdmin,
    GroupCollect,
    GroupFinance,
    GroupAdjust,
    CatalogRead,
    ClsRead,
    LabEntry,
    LabApprove,
    ImagingEntry,
    ImagingApprove,
    ProfileManage,
    Session,
    Admin,
    Debt,
    Discount,
    StockAvailable,
    StockRead,
    StockWrite,
    StockApprove,
    PriceRead,
    BillRead,
    BillManage,
    ClinicRead,
    AdministrativeRead,
    ReadQueue,
    Reception,
    Clinical,
    Examine,
    CancelVisit,
    ManageVisit,
    TransferVisit,
}
impl Permission {
    pub fn allows(self, roles: &[String]) -> bool {
        let has = |r: &str| roles.iter().any(|s| s == r);
        match self {
            Self::ManageAppointments => has("reception") || has("manager"),
            Self::GroupExam => Self::GroupAdmin.allows(roles) || Self::GroupFinance.allows(roles),
            Self::GroupAdmin => has("ksk") || has("manager"),
            Self::GroupCollect | Self::GroupFinance => {
                !has("reception") && (has("cashier") || has("manager"))
            }
            Self::GroupAdjust => has("manager") && !has("reception"),
            Self::LabEntry => has("doctor") || has("lab_tech"),
            Self::LabApprove => has("doctor"),
            Self::ImagingEntry => has("doctor") || has("imaging_tech"),
            Self::ImagingApprove => has("doctor"),
            Self::ClsRead => Self::BillRead.allows(roles) || has("doctor"),
            Self::CatalogRead => {
                has("admin")
                    || has("manager")
                    || has("reception")
                    || has("doctor")
                    || has("lab")
                    || has("stockkeeper")
            }
            Self::ProfileManage => has("manager"),
            Self::StockAvailable => {
                has("reception") || has("doctor") || Self::StockRead.allows(roles)
            }
            Self::StockRead => has("stockkeeper") || has("manager"),
            Self::StockWrite => has("stockkeeper"),
            Self::StockApprove => has("manager"),
            Self::ReadQueue => Self::ClinicRead.allows(roles) || has("manager"),
            Self::ClinicRead => has("reception") || has("doctor") || has("nurse"),
            Self::AdministrativeRead => has("reception") || has("doctor"),
            Self::Reception => has("reception"),
            Self::Clinical => has("doctor") || has("nurse"),
            Self::CancelVisit => has("reception") || has("doctor") || has("manager"),
            Self::ManageVisit => has("manager"),
            Self::TransferVisit => has("doctor") || has("manager"),
            Self::Examine => has("doctor"),
            Self::Session => true,
            Self::Admin => has("admin"),
            Self::Debt => !has("reception") && (has("cashier") || has("manager")),
            Self::Discount | Self::BillManage => has("manager"),
            Self::PriceRead => has("doctor") || Self::BillRead.allows(roles),
            Self::BillRead => has("reception") || has("manager"),
        }
    }
}

pub struct Session<'a> {
    pub(crate) tx: Transaction<'a>,
    pub(crate) user: User,
    digest: Vec<u8>,
    controlled: AtomicBool,
    ticket: Option<CommitTicket>,
}

const USERS: &str = "SELECT id,username,display_name,locked,
    ARRAY(SELECT role_code FROM v2.user_roles WHERE user_id=u.id ORDER BY role_code)
    FROM v2.users u";
fn user(row: tokio_postgres::Row) -> User {
    User {
        id: row.get(0),
        username: row.get(1),
        display_name: row.get(2),
        locked: row.get(3),
        roles: row.get(4),
    }
}

impl<'a> Session<'a> {
    pub async fn begin(
        client: &'a mut Client,
        token: &str,
        permission: Permission,
    ) -> Result<Self> {
        Self::begin_request(client, token, permission, false, None).await
    }

    /// A K16 read needs one database snapshot across all report queries.
    /// This transaction also refreshes the session; it is not READ ONLY.
    pub async fn begin_settlement_read(
        client: &'a mut Client,
        token: &str,
        permission: Permission,
    ) -> Result<Self> {
        Self::begin_request(client, token, permission, true, None).await
    }

    pub async fn begin_request(
        client: &'a mut Client,
        token: &str,
        permission: Permission,
        reporting: bool,
        ticket: Option<CommitTicket>,
    ) -> Result<Self> {
        if reporting && !matches!(permission, Permission::BillRead | Permission::BillManage) {
            return Err(Error::Forbidden);
        }
        if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Unauthorized);
        }
        let digest = Sha256::digest(token.as_bytes()).to_vec();
        let tx = client.transaction().await?;
        // Re-read with a fresh snapshot after waiting for identity review
        // or for the receiving doctor's lock during a handoff.
        if reporting {
            tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
                .await?;
        } else if matches!(
            permission,
            Permission::Reception
                | Permission::LabEntry
                | Permission::LabApprove
                | Permission::ImagingEntry
                | Permission::ImagingApprove
                | Permission::TransferVisit
                | Permission::BillManage
                | Permission::BillRead
                | Permission::PriceRead
                | Permission::StockWrite
                | Permission::StockApprove
        ) {
            tx.batch_execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
                .await?;
        }
        // Serialize admin writes before acquiring actor and target locks in either order.
        if permission == Permission::Admin {
            tx.query_one("SELECT pg_advisory_xact_lock(20261212,3)", &[])
                .await?;
        }
        // Under a reporting snapshot, a concurrent revocation or refresh
        // can invalidate the actor/session rows. Never use an older role
        // or transparently retry the operation on that snapshot.
        let session_error = |error: tokio_postgres::Error| {
            if reporting && error.code() == Some(&SqlState::T_R_SERIALIZATION_FAILURE) {
                Error::Stale
            } else {
                Error::from(error)
            }
        };
        let id: i64 = tx
            .query_opt(
                "SELECT u.id FROM v2.users u JOIN v2.sessions s ON s.user_id=u.id
             WHERE token_hash=$1 AND NOT locked
               AND (locked_until IS NULL OR locked_until<=clock_timestamp())
             FOR NO KEY UPDATE OF u",
                &[&digest],
            )
            .await
            .map_err(session_error)?
            .ok_or(Error::Unauthorized)?
            .get(0);
        // NO KEY UPDATE still serializes actor writes and allows foreign-key checks
        // on a handoff recipient who is waiting on the same visit.
        // Recheck after the user lock: a concurrent reset may have removed the session.
        let refreshed = tx
            .execute(
                "UPDATE v2.sessions SET idle_until=clock_timestamp()+interval '30 minutes'
             WHERE token_hash=$1 AND user_id=$2
               AND expires_at>clock_timestamp() AND idle_until>clock_timestamp()",
                &[&digest, &id],
            )
            .await
            .map_err(session_error)?;
        if refreshed != 1 {
            return Err(Error::Unauthorized);
        }
        let actor = user(
            tx.query_one(&format!("{USERS} WHERE id=$1"), &[&id])
                .await?,
        );
        if !permission.allows(&actor.roles) {
            audit(
                &tx,
                Some(id),
                match permission {
                    Permission::GroupExam
                    | Permission::GroupAdmin
                    | Permission::GroupCollect
                    | Permission::GroupFinance
                    | Permission::GroupAdjust => "ksk.access.denied",
                    Permission::StockAvailable
                    | Permission::StockRead
                    | Permission::StockWrite
                    | Permission::StockApprove => "stock.denied",
                    Permission::Admin => "admin.denied",
                    Permission::ManageAppointments => "appointment.denied",
                    Permission::LabEntry | Permission::LabApprove => "lab.denied",
                    Permission::ImagingEntry | Permission::ImagingApprove => "imaging.denied",
                    Permission::ClsRead => "cls.denied",
                    Permission::CatalogRead => "catalog.denied",
                    Permission::ProfileManage => "profile.denied",
                    Permission::Debt => "debt.denied",
                    Permission::Discount => "discount.denied",
                    Permission::PriceRead | Permission::BillRead | Permission::BillManage => {
                        "billing.denied"
                    }
                    Permission::Session => "session.denied",
                    Permission::ClinicRead | Permission::ReadQueue => "clinic.denied",
                    Permission::AdministrativeRead => "administrative.denied",
                    Permission::Reception => "reception.denied",
                    Permission::Clinical => "allergy.denied",
                    Permission::CancelVisit => "cancel.denied",
                    Permission::ManageVisit | Permission::TransferVisit => "transfer.denied",
                    Permission::Examine => "examination.denied",
                },
                Some(id),
            )
            .await?;
            commit_gate::commit(tx, ticket.as_ref(), false).await?;
            return Err(Error::Forbidden);
        }
        Ok(Self {
            tx,
            user: actor,
            digest,
            controlled: AtomicBool::new(false),
            ticket,
        })
    }

    // Called under the K8 lock for controlled inventory and also by K15
    // returns, cancellations and disposal acknowledgements without a stock movement.
    pub(crate) async fn guard_controlled(&self) -> Result<()> {
        if let Some(ticket) = &self.ticket {
            ticket.check()?;
        }
        if !self.controlled.load(Ordering::Relaxed) {
            crate::integrity::verify_integrity(&self.tx)
                .await
                .map_err(|_| Error::Unavailable)?;
            self.controlled.store(true, Ordering::Relaxed);
        }
        Ok(())
    }

    pub async fn commit(self) -> Result<()> {
        // Includes uncommitted ledger, audit and request receipt writes.
        // Dropping the transaction on any error rolls back the entire unit.
        commit_gate::commit(self.tx, self.ticket.as_ref(), self.controlled.into_inner()).await
    }

    pub async fn rollback(self) -> Result<()> {
        self.tx.rollback().await?;
        Ok(())
    }

    async fn record(&self, event: &'static str, target: i64) -> Result<()> {
        audit(&self.tx, Some(self.user.id), event, Some(target)).await
    }

    pub async fn current(&self) -> Result<&User> {
        self.record("session.view", self.user.id).await?;
        Ok(&self.user)
    }

    pub async fn logout(&self) -> Result<()> {
        self.tx
            .execute(
                "DELETE FROM v2.sessions WHERE token_hash=$1",
                &[&self.digest],
            )
            .await?;
        self.record("logout", self.user.id).await
    }

    pub async fn change(&self, current: String, new: String) -> Result<()> {
        let id = self.user.id;
        let stored = self
            .tx
            .query_one("SELECT password_hash FROM v2.users WHERE id=$1", &[&id])
            .await?
            .get(0);
        if !verify(current, Some(stored)).await? {
            return Err(Error::Forbidden);
        }
        self.password(id, new, "password.change").await
    }

    async fn password(&self, id: i64, new: String, event: &'static str) -> Result<()> {
        let digest = hash(new).await?;
        self.tx
            .execute(
                "UPDATE v2.users SET password_hash=$2,failures=0,locked_until=NULL WHERE id=$1",
                &[&id, &digest],
            )
            .await?;
        revoke(&self.tx, id).await?;
        self.record(event, id).await
    }

    fn admin(&self) -> Result<()> {
        if Permission::Admin.allows(&self.user.roles) {
            Ok(())
        } else {
            Err(Error::Forbidden)
        }
    }

    pub async fn users(&self) -> Result<Vec<User>> {
        self.admin()?;
        audit(&self.tx, Some(self.user.id), "users.list", None).await?;
        Ok(self
            .tx
            .query(&format!("{USERS} ORDER BY id"), &[])
            .await?
            .into_iter()
            .map(user)
            .collect())
    }

    pub async fn create(
        &self,
        username: &str,
        name: &str,
        password: String,
        roles: &[String],
    ) -> Result<i64> {
        self.admin()?;
        let id = insert(&self.tx, username, name, password, roles).await?;
        self.record("user.create", id).await?;
        Ok(id)
    }

    async fn target(&self, id: i64) -> Result<()> {
        self.admin()?;
        if id == self.user.id {
            return Err(Error::Forbidden);
        }
        self.tx
            .query_opt("SELECT 1 FROM v2.users WHERE id=$1 FOR UPDATE", &[&id])
            .await?
            .ok_or(Error::NotFound)?;
        Ok(())
    }

    pub async fn rename(&self, id: i64, name: &str) -> Result<()> {
        self.admin()?;
        if self
            .tx
            .execute(
                "UPDATE v2.users SET display_name=$2 WHERE id=$1",
                &[&id, &name],
            )
            .await?
            == 0
        {
            return Err(Error::NotFound);
        }
        self.record("user.edit", id).await
    }

    pub async fn set_locked(&self, id: i64, locked: bool) -> Result<()> {
        self.target(id).await?;
        self.tx
            .execute(
                "UPDATE v2.users SET locked=$2,failures=0,locked_until=NULL WHERE id=$1",
                &[&id, &locked],
            )
            .await?;
        if locked {
            revoke(&self.tx, id).await?;
        }
        self.record(if locked { "user.lock" } else { "user.unlock" }, id)
            .await
    }

    pub async fn roles(&self, id: i64, roles: &[String]) -> Result<()> {
        self.target(id).await?;
        assign(&self.tx, id, roles).await?;
        revoke(&self.tx, id).await?;
        self.record("user.roles", id).await
    }

    pub async fn reset(&self, id: i64, password: String) -> Result<()> {
        self.target(id).await?;
        self.password(id, password, "password.reset").await
    }
}
