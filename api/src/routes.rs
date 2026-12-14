mod appointments;
mod ecg_pdf;
use super::*;
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Query},
    http::{HeaderMap, Uri, header},
    routing::{MethodFilter, on},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use store::auth::{self, Error, Permission, Result, Session, User};
use store::integrity::deployment::RuntimeLease;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Endpoint {
    ControlledStockQuery,
    ControlledStockPolicy,
    GroupExamQuery,
    GroupExamCommand,
    AppointmentList,
    AppointmentSearch,
    AppointmentPatients,
    AppointmentDetail,
    AppointmentCreate,
    AppointmentReschedule,
    AppointmentCancel,
    AppointmentStatus,
    PrintPreview,
    PrintIssue,
    PrintPaperRead,
    PrintPaperChange,
    CatalogList,
    CatalogVersions,
    UltrasoundSettings,
    ChangeUltrasoundSettings,
    ImagingOrders,
    ImagingOrder,
    ImagingView,
    ImagingUpload,
    ImagingSave,
    ApproveImaging,
    EcgUpload,
    EcgFile,
    LabOrders,
    LabOrder,
    LabEnter,
    ApproveLab,
    ClsAvailable,
    ClsOrders,
    ClsOrder,
    ClsPay,
    ClsPerform,
    ClsAdjustments,
    ClsRequest,
    ClsDecide,
    SettlementDay,
    SettlementReports,
    SettlementCorrections,
    AssignCashier,
    Handover,
    MatchTransfer,
    ReturnHandover,
    CloseDay,
    CorrectReceipt,
    SalePrices,
    SaleOrders,
    SaleReceipts,
    SaleReturns,
    SaleDisposals,
    SalePreview,
    SalePublish,
    SalePay,
    SaleDiscount,
    SaleRequest,
    SaleApprove,
    SaleReject,
    SaleCancel,
    SalePrint,
    SaleDispose,
    Health,
    Login,
    Logout,
    Current,
    Change,
    List,
    Create,
    Edit,
    Lock,
    Unlock,
    Roles,
    PractitionerRead,
    PractitionerEdit,
    PractitionerList,
    ClinicProfileRead,
    ClinicProfileEdit,
    Reset,
    DebtRead,
    DebtWrite,
    ApproveDiscount,
    PatientRead,
    AdministrativeGet,
    AdministrativePatch,
    PatientSearch,
    PatientCreate,
    PatientEdit,
    AllergyRead,
    AllergyAppend,
    VisitRead,
    VisitRegister,
    VisitCancel,
    VisitTransfer,
    QueueRead,
    QueueEnter,
    QueueProgress,
    Icd,
    ExamRead,
    ExamSave,
    ExamFinish,
    ExamCorrect,
    Drugs,
    PrescriptionRead,
    PrescriptionSave,
    Prices,
    PublishPrices,
    Bills,
    Billing(Action),
    Available,
    Lots,
    Alerts,
    Ledger,
    Requests,
    Receive,
    Preview,
    Issue,
    RequestChange,
    ApproveChange,
}
use Endpoint::*;
use store::clinic::billing::{Action, Command};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Access {
    Public,
    Required(Permission),
}

impl Endpoint {
    // Exhaustive by construction. No default public policy for new operations.
    fn access(self) -> Access {
        use Permission::*;
        match self {
            GroupExamQuery | GroupExamCommand => Access::Required(GroupExam),
            ControlledStockQuery => Access::Required(StockRead),
            ControlledStockPolicy => Access::Required(StockApprove),
            AppointmentList
            | AppointmentSearch
            | AppointmentPatients
            | AppointmentDetail
            | AppointmentCreate
            | AppointmentReschedule
            | AppointmentCancel
            | AppointmentStatus => Access::Required(ManageAppointments),
            PrintPreview | PrintIssue => Access::Required(Session),
            PrintPaperRead | PrintPaperChange | UltrasoundSettings | ChangeUltrasoundSettings => {
                Access::Required(ProfileManage)
            }
            CatalogList | CatalogVersions => Access::Required(CatalogRead),
            ImagingOrders | ImagingOrder | ImagingView | ImagingUpload | ImagingSave
            | EcgUpload | EcgFile => Access::Required(ImagingEntry),
            ApproveImaging => Access::Required(ImagingApprove),
            LabOrders | LabOrder | LabEnter => Access::Required(LabEntry),
            ApproveLab => Access::Required(LabApprove),
            ClsAvailable | ClsOrder | ClsPerform => Access::Required(Examine),
            ClsOrders | ClsAdjustments | ClsRequest => Access::Required(ClsRead),
            ClsDecide => Access::Required(BillManage),
            ClsPay => Access::Required(Reception),
            SettlementDay | MatchTransfer => Access::Required(BillRead),
            Handover => Access::Required(Reception),
            AssignCashier
            | SettlementReports
            | SettlementCorrections
            | ReturnHandover
            | CloseDay
            | CorrectReceipt => Access::Required(BillManage),
            SalePrices => Access::Required(StockAvailable),
            SaleOrders => Access::Required(BillRead),
            SaleReceipts => Access::Required(BillRead),
            SaleReturns => Access::Required(BillRead),
            SaleDisposals => Access::Required(StockRead),
            SalePreview => Access::Required(BillRead),
            SalePublish => Access::Required(BillManage),
            SalePay => Access::Required(Reception),
            SaleDiscount => Access::Required(BillManage),
            SaleRequest => Access::Required(Reception),
            SaleApprove => Access::Required(BillManage),
            SaleReject => Access::Required(BillManage),
            SaleCancel => Access::Required(BillManage),
            SalePrint => Access::Required(Reception),
            SaleDispose => Access::Required(StockWrite),
            Health | Login => Access::Public,
            Available => Access::Required(StockAvailable),
            Lots | Alerts | Ledger | Requests => Access::Required(StockRead),
            Receive | Preview | Issue | RequestChange => Access::Required(StockWrite),
            ApproveChange => Access::Required(StockApprove),
            Current | Change | Logout => Access::Required(Session),
            List | Create | Edit | Lock | Unlock | Roles | Reset => Access::Required(Admin),
            PractitionerRead | PractitionerEdit | PractitionerList | ClinicProfileRead
            | ClinicProfileEdit => Access::Required(ProfileManage),
            DebtRead | DebtWrite => Access::Required(Debt),
            ApproveDiscount => Access::Required(Discount),
            Prices => Access::Required(PriceRead),
            Bills => Access::Required(BillRead),
            PublishPrices
            | Billing(Action::Discount | Action::Refund | Action::Cancel | Action::NoCharge) => {
                Access::Required(BillManage)
            }
            Billing(Action::Select | Action::Pay | Action::Print) => Access::Required(Reception),
            PatientRead | PatientSearch | VisitRead => Access::Required(ClinicRead),
            AdministrativeGet => Access::Required(AdministrativeRead),
            AdministrativePatch => Access::Required(Reception),
            QueueRead => Access::Required(ReadQueue),
            VisitCancel => Access::Required(CancelVisit),
            VisitTransfer => Access::Required(TransferVisit),
            PatientCreate | PatientEdit | VisitRegister | QueueEnter => Access::Required(Reception),
            AllergyRead | AllergyAppend => Access::Required(Clinical),
            Icd | ExamRead | ExamSave | ExamFinish | ExamCorrect | QueueProgress | Drugs
            | PrescriptionRead | PrescriptionSave => Access::Required(Examine),
        }
    }
}

const ROUTES: &[(MethodFilter, &str, Endpoint)] = &[
    (
        MethodFilter::POST,
        "controlled-stock/query",
        ControlledStockQuery,
    ),
    (
        MethodFilter::POST,
        "controlled-stock/policy",
        ControlledStockPolicy,
    ),
    (MethodFilter::POST, "group-exam/query", GroupExamQuery),
    (MethodFilter::POST, "group-exam/command", GroupExamCommand),
    (MethodFilter::GET, "appointments", AppointmentList),
    (MethodFilter::POST, "appointments", AppointmentCreate),
    (MethodFilter::POST, "appointments/search", AppointmentSearch),
    (
        MethodFilter::POST,
        "appointments/patients",
        AppointmentPatients,
    ),
    (MethodFilter::GET, "appointments/{id}", AppointmentDetail),
    (
        MethodFilter::POST,
        "appointments/{id}/reschedule",
        AppointmentReschedule,
    ),
    (
        MethodFilter::POST,
        "appointments/{id}/cancel",
        AppointmentCancel,
    ),
    (
        MethodFilter::POST,
        "appointments/{id}/status",
        AppointmentStatus,
    ),
    (MethodFilter::GET, "printing/preview", PrintPreview),
    (MethodFilter::POST, "printing/issue", PrintIssue),
    (MethodFilter::GET, "printing/paper-defaults", PrintPaperRead),
    (
        MethodFilter::PATCH,
        "printing/paper-defaults",
        PrintPaperChange,
    ),
    (MethodFilter::GET, "settlement", SettlementDay),
    (MethodFilter::GET, "settlement/reports", SettlementReports),
    (
        MethodFilter::GET,
        "settlement/corrections",
        SettlementCorrections,
    ),
    (MethodFilter::POST, "settlement/assign", AssignCashier),
    (MethodFilter::POST, "settlement/handover", Handover),
    (MethodFilter::POST, "settlement/match", MatchTransfer),
    (MethodFilter::POST, "settlement/return", ReturnHandover),
    (MethodFilter::POST, "settlement/close", CloseDay),
    (MethodFilter::POST, "settlement/correct", CorrectReceipt),
    (MethodFilter::GET, "drug-sales/prices", SalePrices),
    (MethodFilter::GET, "drug-sales/orders", SaleOrders),
    (MethodFilter::GET, "drug-sales/receipts", SaleReceipts),
    (MethodFilter::GET, "drug-sales/returns", SaleReturns),
    (MethodFilter::GET, "drug-sales/disposals", SaleDisposals),
    (MethodFilter::POST, "drug-sales/preview", SalePreview),
    (MethodFilter::POST, "drug-sales/prices", SalePublish),
    (MethodFilter::POST, "drug-sales/pay", SalePay),
    (MethodFilter::POST, "drug-sales/discount", SaleDiscount),
    (MethodFilter::POST, "drug-sales/request", SaleRequest),
    (MethodFilter::POST, "drug-sales/approve", SaleApprove),
    (MethodFilter::POST, "drug-sales/reject", SaleReject),
    (MethodFilter::POST, "drug-sales/cancel", SaleCancel),
    (MethodFilter::POST, "drug-sales/print", SalePrint),
    (MethodFilter::POST, "drug-sales/dispose", SaleDispose),
    (MethodFilter::GET, "stock/available", Available),
    (MethodFilter::GET, "stock/lots", Lots),
    (MethodFilter::GET, "stock/alerts", Alerts),
    (MethodFilter::GET, "stock/ledger", Ledger),
    (MethodFilter::GET, "stock/requests", Requests),
    (MethodFilter::POST, "stock/receive", Receive),
    (MethodFilter::POST, "stock/preview", Preview),
    (MethodFilter::POST, "stock/issue", Issue),
    (MethodFilter::POST, "stock/request", RequestChange),
    (MethodFilter::POST, "stock/approve", ApproveChange),
    (MethodFilter::GET, "catalogs", CatalogList),
    (MethodFilter::GET, "catalogs/versions", CatalogVersions),
    (
        MethodFilter::GET,
        "imaging/ultrasound-settings",
        UltrasoundSettings,
    ),
    (
        MethodFilter::POST,
        "imaging/ultrasound-settings",
        ChangeUltrasoundSettings,
    ),
    (MethodFilter::GET, "imaging/orders", ImagingOrders),
    (MethodFilter::GET, "imaging/order", ImagingOrder),
    (MethodFilter::GET, "imaging/image", ImagingView),
    (MethodFilter::POST, "imaging/images", ImagingUpload),
    (MethodFilter::POST, "imaging/reports", ImagingSave),
    (MethodFilter::POST, "imaging/approve", ApproveImaging),
    (MethodFilter::POST, "imaging/ecg", EcgUpload),
    (MethodFilter::GET, "imaging/ecg-file", EcgFile),
    (MethodFilter::GET, "lab/orders", LabOrders),
    (MethodFilter::GET, "lab/order", LabOrder),
    (MethodFilter::POST, "lab/results", LabEnter),
    (MethodFilter::POST, "lab/approve", ApproveLab),
    (MethodFilter::GET, "cls/available", ClsAvailable),
    (MethodFilter::GET, "cls/orders", ClsOrders),
    (MethodFilter::POST, "cls/orders", ClsOrder),
    (MethodFilter::POST, "cls/payments", ClsPay),
    (MethodFilter::POST, "cls/perform", ClsPerform),
    (MethodFilter::GET, "cls/adjustments", ClsAdjustments),
    (MethodFilter::POST, "cls/adjustments", ClsRequest),
    (MethodFilter::POST, "cls/adjustments/decide", ClsDecide),
    (MethodFilter::GET, "icd", Icd),
    (MethodFilter::GET, "drugs", Drugs),
    (MethodFilter::GET, "prescriptions", PrescriptionRead),
    (MethodFilter::PATCH, "prescriptions", PrescriptionSave),
    (MethodFilter::GET, "exams", ExamRead),
    (MethodFilter::PATCH, "exams", ExamSave),
    (MethodFilter::POST, "exams/finish", ExamFinish),
    (MethodFilter::POST, "exams/corrections", ExamCorrect),
    (MethodFilter::GET, "health", Health),
    (MethodFilter::POST, "login", Login),
    (MethodFilter::POST, "logout", Logout),
    (MethodFilter::GET, "session", Current),
    (MethodFilter::POST, "password", Change),
    (MethodFilter::GET, "users", List),
    (MethodFilter::POST, "users", Create),
    (MethodFilter::PATCH, "users", Edit),
    (MethodFilter::POST, "users/lock", Lock),
    (MethodFilter::POST, "users/unlock", Unlock),
    (MethodFilter::POST, "users/roles", Roles),
    (MethodFilter::POST, "users/reset-password", Reset),
    (MethodFilter::GET, "users/practitioner", PractitionerRead),
    (MethodFilter::PATCH, "users/practitioner", PractitionerEdit),
    (MethodFilter::GET, "practitioners", PractitionerList),
    (MethodFilter::GET, "clinic-profile", ClinicProfileRead),
    (MethodFilter::PATCH, "clinic-profile", ClinicProfileEdit),
    (MethodFilter::GET, "patients", PatientRead),
    (
        MethodFilter::GET,
        "patients/administrative",
        AdministrativeGet,
    ),
    (
        MethodFilter::PATCH,
        "patients/administrative",
        AdministrativePatch,
    ),
    (MethodFilter::POST, "patients/search", PatientSearch),
    (MethodFilter::POST, "patients", PatientCreate),
    (MethodFilter::PATCH, "patients", PatientEdit),
    (MethodFilter::GET, "patients/allergies", AllergyRead),
    (MethodFilter::POST, "patients/allergies", AllergyAppend),
    (MethodFilter::GET, "visits", VisitRead),
    (MethodFilter::POST, "visits", VisitRegister),
    (MethodFilter::PATCH, "visits", VisitCancel),
    (MethodFilter::POST, "visits/transfer", VisitTransfer),
    (MethodFilter::GET, "queue", QueueRead),
    (MethodFilter::POST, "queue", QueueEnter),
    (MethodFilter::PATCH, "queue", QueueProgress),
    (MethodFilter::GET, "billing/prices", Prices),
    (MethodFilter::POST, "billing/prices", PublishPrices),
    (MethodFilter::GET, "billing", Bills),
    (
        MethodFilter::POST,
        "billing/select",
        Billing(Action::Select),
    ),
    (MethodFilter::POST, "billing/pay", Billing(Action::Pay)),
    (
        MethodFilter::POST,
        "billing/discount",
        Billing(Action::Discount),
    ),
    (
        MethodFilter::POST,
        "billing/cancel",
        Billing(Action::Cancel),
    ),
    (
        MethodFilter::POST,
        "billing/refund",
        Billing(Action::Refund),
    ),
    (
        MethodFilter::POST,
        "billing/no-charge",
        Billing(Action::NoCharge),
    ),
    (MethodFilter::POST, "billing/print", Billing(Action::Print)),
    (MethodFilter::GET, "debts", DebtRead),
    (MethodFilter::POST, "debts", DebtWrite),
    (MethodFilter::POST, "discounts/approve", ApproveDiscount),
];

// All dynamic routes currently have one numeric appointment id. Matching
// the same route shape as Axum keeps the undeclared-route guard fail-closed.
fn declared_path(pattern: &str, path: &str) -> bool {
    if let Some(tail) = pattern.strip_prefix("appointments/{id}") {
        let Some(path) = path.strip_prefix("appointments/") else {
            return false;
        };
        let id = path.split('/').next().unwrap_or_default();
        !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_digit())
            && path.get(id.len()..) == Some(tail)
    } else {
        pattern == path
    }
}

// Also reject routes added directly to the router outside the registry.
pub(super) async fn require_declaration(req: Request, next: Next) -> Response {
    let path = req.uri().path().strip_prefix("/api/v2/");
    let method = MethodFilter::try_from(req.method().clone()).ok();
    if !ROUTES
        .iter()
        .any(|(_, p, _)| path.is_some_and(|path| declared_path(p, path)))
    {
        return failure(Error::Forbidden);
    }
    if !ROUTES
        .iter()
        .any(|(m, p, _)| path.is_some_and(|path| declared_path(p, path)) && Some(*m) == method)
    {
        return ApiError::Method.into_response();
    }
    next.run(req).await
}

pub(super) fn registered(expires: Option<i64>) -> Router<Arc<str>> {
    let mut router = Router::new();
    for &(method, path, op) in ROUTES {
        // At most 30 service names of 80 Unicode characters; JSON serializers
        // can escape a non-BMP character as two six-byte surrogate sequences.
        let max_bytes = if matches!(op, GroupExamQuery | GroupExamCommand) {
            // Allow a bounded 256 KiB CSV encoded as JSON even if characters are escaped.
            2 * 1024 * 1024
        } else if op == AppointmentCreate {
            // WinUI JSON may use two six-byte escapes per Unicode scalar.
            // 500 for reason + 1,000 for preparation, plus IDs, time and syntax.
            use store::clinic::appointments::{PREPARATION_LIMIT, REASON_LIMIT};
            (REASON_LIMIT + PREPARATION_LIMIT) * 12 + 1024
        } else if op == EcgUpload {
            ecg_pdf::BODY_MAX
        } else if op == ImagingUpload {
            // Largest allowed encoded image (12 MiB) + bounded envelope.
            16 * 1024 * 1024 + 2048
        } else if op == ImagingSave {
            800 * 1024
        } else if matches!(
            op,
            PublishPrices
                | SalePublish
                | SalePreview
                | SalePay
                | SaleDiscount
                | SaleRequest
                | LabEnter
        ) {
            32 * 1024
        } else {
            8192
        };
        router = router.route(
            &format!("/api/v2/{path}"),
            on(
                method,
                move |state: State<Arc<str>>,
                      uri: Uri,
                      headers: HeaderMap,
                      ticket: Option<axum::Extension<auth::CommitTicket>>,
                      lease: Option<axum::Extension<RuntimeLease>>,
                      body: std::result::Result<
                    Bytes,
                    axum::extract::rejection::BytesRejection,
                >| async move {
                    // A slow upload may have started before KN2 closed admission.
                    let ticket = ticket.map(|axum::Extension(t)| t);
                    if ticket.as_ref().is_some_and(|t| t.check().is_err()) {
                        return integrity_gate::blocked(op == Health, expires);
                    }
                    let body = match body {
                        Ok(body) => body,
                        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
                            let mut r = match op {
                                EcgUpload => failure(Error::Imaging("ECG_SIZE_LIMIT")),
                                GroupExamQuery | GroupExamCommand => {
                                    failure(Error::GroupExam("GROUP_BODY_LIMIT"))
                                }
                                AppointmentCreate
                                | AppointmentCancel
                                | AppointmentReschedule
                                | AppointmentStatus
                                | AppointmentPatients
                                | AppointmentSearch => failure(Error::AppointmentField("body")),
                                _ => return e.into_response(),
                            };
                            r.headers_mut().insert(
                                header::CACHE_CONTROL,
                                HeaderValue::from_static("no-store"),
                            );
                            return r;
                        }
                        Err(e) => return e.into_response(),
                    };
                    if op == Health && op.access() == Access::Public {
                        let challenges = headers.get_all("x-minhduc-runtime-challenge");
                        let mut values = challenges.iter();
                        let challenge = match (values.next(), values.next()) {
                            (None, None) => None,
                            (Some(v), None) => Some(v.to_str().unwrap_or_default()),
                            _ => Some(""),
                        };
                        let mut response =
                            health(state, expires, challenge, lease.map(|l| l.0)).await;
                        response
                            .headers_mut()
                            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                        return response;
                    }
                    let mut response =
                        match dispatch(&state.0, op, uri, headers, body, ticket).await {
                            Ok(value) => Json(value).into_response(),
                            Err(e) => failure(e),
                        };
                    response
                        .headers_mut()
                        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    response
                },
            )
            .layer(DefaultBodyLimit::max(max_bytes)),
        );
    }
    router
}

fn failure(e: Error) -> Response {
    use Error::*;
    let (status, code, message) = match e {
        Catalog { code, .. } => match code {
            "CATALOG_STALE" => (
                StatusCode::CONFLICT,
                code,
                "Danh mục hoặc nội dung đã đổi. Hãy xem trước lại bằng chính tài khoản này.",
            ),
            "CATALOG_DUPLICATE" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Trùng mã hoặc tên trong danh mục. Kiểm tra dòng được đánh dấu.",
            ),
            "CATALOG_PARENT" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Kiểm tra mã tỉnh đang dùng và các xã trực thuộc.",
            ),
            _ => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Kiểm tra loại, nguồn và định dạng trường danh mục.",
            ),
        },
        SettlementNotEnded => (
            StatusCode::CONFLICT,
            "SETTLEMENT_NOT_ENDED",
            "Chỉ chốt sau 00:00 ngày hôm sau theo giờ Việt Nam",
        ),
        SettlementClosed => (
            StatusCode::CONFLICT,
            "SETTLEMENT_CLOSED",
            "Ngày đã chốt. Không thể ghi lùi; hãy lập điều chỉnh vào ngày hiện tại",
        ),
        SettlementLimit => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SETTLEMENT_SNAPSHOT_LIMIT",
            "Ảnh chụp ngày vượt 8.300.000 byte hoặc báo cáo vượt 32 MiB. Không cắt dữ liệu; hãy kiểm tra từng ngày.",
        ),
        SettlementCheck => (
            StatusCode::CONFLICT,
            "SETTLEMENT_CHECK",
            "Cần kiểm tra số liệu nguồn, giới hạn báo cáo hoặc điều chỉnh đang có trên phiếu",
        ),
        SettlementState => (
            StatusCode::CONFLICT,
            "SETTLEMENT_STATE",
            "Bàn giao hoặc đối chiếu không còn phù hợp. Hãy tải lại; trả bàn giao nếu sổ đã thay đổi",
        ),
        SettlementDay => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SETTLEMENT_DAY",
            "Kiểm tra ngày Việt Nam, không chọn ngày tương lai hoặc khoảng quá 31 ngày",
        ),
        SettlementReason => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SETTLEMENT_REASON_REQUIRED",
            "Cần lý do rõ ràng từ 1 đến 500 ký tự",
        ),
        SettlementAmount(_) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SETTLEMENT_AMOUNT",
            "Số tiền không hợp lệ hoặc vượt giới hạn điều chỉnh phiếu",
        ),
        SettlementReference("receptionist_id") => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SETTLEMENT_REFERENCE",
            "Hãy chọn một lễ tân khác đang hoạt động",
        ),
        SettlementReference(_) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "SETTLEMENT_REFERENCE",
            "Kiểm tra mã đối chiếu hoặc phiếu thu đã chốt, chưa hủy, chưa hoàn",
        ),
        SaleRxLocked => (
            StatusCode::CONFLICT,
            "SALE_RX_LOCKED",
            "Chỉ bán thuốc theo đơn có phiếu khám đã hoàn tất",
        ),
        SaleLine { code, .. } => (
            if matches!(
                code,
                "STOCK_SHORTAGE" | "STOCK_UNVERIFIED" | "SALE_PRICE_MISSING"
            ) {
                StatusCode::CONFLICT
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            },
            code,
            match code {
                "STOCK_SHORTAGE" => "Không đủ tồn khả dụng",
                "STOCK_UNVERIFIED" => "Thuốc trong kho không khớp phiên bản thuốc đã kê",
                "SALE_PRICE_MISSING" => "Chưa có giá bán cho thuốc này",
                "SALE_QUANTITY" => "Số lượng phải dương, không vượt số còn được mua hoặc trả",
                "SALE_PRICE_INVALID" => "Kiểm tra đơn giá và thành tiền của thuốc",
                _ => "Dòng thuốc không đúng đơn, phiếu gốc hoặc bị lặp",
            },
        ),
        ControlledUnconfigured => (
            StatusCode::CONFLICT,
            "CONTROLLED_UNCONFIGURED",
            "Thuốc kiểm soát chưa cấu hình giới hạn; chưa được xuất hoặc cấp phát.",
        ),
        ControlledReconfirm => (
            StatusCode::CONFLICT,
            "CONTROLLED_RECONFIRM",
            "Định danh thuốc kiểm soát cần được quản lý xác nhận lại. Tạm chặn nhập, xuất và cấp phát.",
        ),
        ControlledIdentityInStock => (
            StatusCode::CONFLICT,
            "CONTROLLED_IDENTITY_IN_STOCK",
            "Mã thuốc đã gắn với các lô của chế phẩm cũ. Dùng mã và tên riêng cho chế phẩm mới.",
        ),
        ControlledLimit => (
            StatusCode::CONFLICT,
            "CONTROLLED_LIMIT",
            "Tổng số lượng thuốc kiểm soát trên chứng từ vượt giới hạn đã cấu hình.",
        ),
        StockInvalid(_) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "STOCK_INVALID",
            "Dữ liệu kho không hợp lệ. Kiểm tra trường được đánh dấu",
        ),
        StockShortage => (
            StatusCode::CONFLICT,
            "STOCK_SHORTAGE",
            "Không đủ tồn phù hợp. Kiểm tra số lượng và hạn dùng",
        ),
        StockStale => (
            StatusCode::CONFLICT,
            "STOCK_STALE",
            "Tồn kho, ngày hoặc nội dung xác nhận đã đổi. Tải lại và kiểm tra trước khi lập lại",
        ),
        StockDuplicate => (
            StatusCode::CONFLICT,
            "STOCK_DUPLICATE",
            "Chứng từ đã được ghi. Kiểm tra sổ và yêu cầu chờ duyệt",
        ),
        StockUnverified => (
            StatusCode::CONFLICT,
            "STOCK_UNVERIFIED",
            "Chưa xác minh đủ hoạt chất. Cần quản trị viên nạp lại danh mục trước khi nhập kho",
        ),
        StockUnit => (
            StatusCode::CONFLICT,
            "STOCK_UNIT",
            "Đơn vị nhỏ nhất không khớp với đơn vị đã chốt cho thuốc này",
        ),
        StockReversed => (
            StatusCode::CONFLICT,
            "STOCK_REVERSED",
            "Không thể đảo dòng đã đảo hoặc dòng đảo",
        ),
        GroupRoster(_) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "GROUP_ROSTER_INVALID",
            "Danh sách khám đoàn có dòng không hợp lệ. Chưa ghi bất kỳ dòng nào.",
        ),
        GroupExam(code) => {
            let (status, code, message) = match code {
                "GROUP_BODY_LIMIT" => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    code,
                    "Nội dung gửi quá lớn. Tệp danh sách CSV tối đa 256 KiB.",
                ),
                "GROUP_NOT_FOUND" => (
                    StatusCode::NOT_FOUND,
                    code,
                    "Không tìm thấy hồ sơ khám đoàn.",
                ),
                "GROUP_DUPLICATE" => (
                    StatusCode::CONFLICT,
                    code,
                    "Mã hoặc hồ sơ khám đoàn đã tồn tại.",
                ),
                "GROUP_PATIENT_MATCH_REQUIRED" => (
                    StatusCode::CONFLICT,
                    code,
                    "Có hồ sơ bệnh nhân gần trùng. Hãy tải lại danh sách ứng viên, đối chiếu và xác nhận gắn hồ sơ có sẵn.",
                ),
                "GROUP_STATE" => (
                    StatusCode::CONFLICT,
                    code,
                    "Trạng thái hồ sơ khám đoàn không còn phù hợp. Hãy tải lại.",
                ),
                "GROUP_AMOUNT" => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    code,
                    "Số tiền không hợp lệ hoặc vượt số còn lại.",
                ),
                "GROUP_STALE" => (
                    StatusCode::CONFLICT,
                    code,
                    "Dữ liệu khám đoàn đã thay đổi. Hãy tải lại.",
                ),
                field if field.starts_with("GROUP_") => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    code,
                    "Kiểm tra dữ liệu khám đoàn trước khi lưu.",
                ),
                field if field.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "KSK_FIELD",
                    match field {
                        "date" | "from" | "to" | "birth_date" | "signed_on" | "valid_from"
                        | "valid_to" | "exam_date" => {
                            "Kiểm tra ngày hợp lệ và thứ tự ngày của hồ sơ khám đoàn."
                        }
                        "code" | "member_code" => {
                            "Mã chỉ gồm 1–32 chữ không dấu, chữ số, gạch ngang hoặc gạch dưới."
                        }
                        "tax_code" => "Mã số thuế cần gồm 10 hoặc 13 chữ số.",
                        "phone" => "Số điện thoại không hợp lệ.",
                        "email" => "Địa chỉ email không hợp lệ.",
                        "name" | "full_name" => "Nhập tên hợp lệ, không vượt độ dài cho phép.",
                        "csv" => "Chọn tệp CSV UTF-8 hợp lệ trong giới hạn cho phép.",
                        "confirmed" => "Cần xác nhận rõ trước khi gắn hồ sơ bệnh nhân.",
                        _ => "Kiểm tra trường dữ liệu của hồ sơ khám đoàn.",
                    },
                ),
                literal => (StatusCode::UNPROCESSABLE_ENTITY, "KSK_FIELD", literal),
            };
            (status, code, message)
        }
        AppointmentField(field) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "APPOINTMENT_FIELD",
            match field {
                "scheduled_at" => {
                    "Ngày giờ hẹn không hợp lệ: dùng năm từ 1601 đến 9999 và chọn giờ hẹn sau hiện tại khi tạo hoặc hẹn lại"
                }
                "visit_id" => "Lượt khám không thuộc bệnh nhân hoặc đã hủy",
                "patient_id" => "Chọn bệnh nhân đã có hồ sơ",
                "from" | "to" => {
                    "Chọn khoảng tối đa 31 ngày theo giờ Việt Nam, trong các năm từ 1601 đến 9999"
                }
                "reason" => "Nhập lý do từ 1 đến 500 ký tự",
                "preparation" => "Ghi chú chuẩn bị tối đa 1.000 ký tự",
                "q" => "Nhập tên hoặc mã tìm kiếm tối đa 120 ký tự",
                "body" => "Nội dung lịch hẹn quá dài. Hãy rút gọn nội dung rồi thử lại.",
                _ => "Giá trị trường lịch hẹn không hợp lệ hoặc còn thiếu",
            },
        ),
        AppointmentMissing => (
            StatusCode::NOT_FOUND,
            "APPOINTMENT_NOT_FOUND",
            "Không tìm thấy lịch hẹn",
        ),
        AppointmentDuplicate => (
            StatusCode::CONFLICT,
            "APPOINTMENT_DUPLICATE",
            "Bệnh nhân đã có lịch đang hiệu lực vào thời điểm này",
        ),
        AppointmentState => (
            StatusCode::CONFLICT,
            "APPOINTMENT_STATE",
            "Không thể thực hiện theo trạng thái hoặc thời điểm của lịch hẹn",
        ),
        AdministrativeField(field) => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_ADMINISTRATIVE_FIELD",
            match field {
                "patient" => "Cần gửi ít nhất một trường hành chính",
                "emergency_phone" => "Số điện thoại liên hệ khẩn cần có 7–15 chữ số",
                "sex" => "Chọn Nam, Nữ, Khác, Không rõ hoặc để trống",
                "reason" => "Cần nhập lý do lưu hồ sơ phòng khám",
                "issued_on" => "Nhập ngày cấp hợp lệ theo dạng YYYY-MM-DD",
                "logo_path" => "Dùng đường dẫn tương đối trong thư mục logo của máy chủ",
                "commune_code" => "Xã/phường không thuộc tỉnh đã chọn hoặc đã ngừng dùng",
                "occupation_code" | "province_code" | "ethnicity_code" => {
                    "Hãy chọn mã đang sử dụng trong danh mục"
                }
                _ => "Giá trị trường hành chính không hợp lệ",
            },
        ),
        Field(field) => (
            StatusCode::BAD_REQUEST,
            "INVALID_FIELD",
            match field {
                "paper" => "Chỉ hỗ trợ khổ giấy A4, A5 hoặc F4.",
                "appointment_paper" => "Giấy hẹn chỉ hỗ trợ khổ A4 dọc.",
                "ksk_form03_paper" => "Mẫu 03 bản tạm chỉ hỗ trợ khổ A4 dọc.",
                "ksk_receipt_paper" => "Biên nhận khám đoàn chỉ hỗ trợ khổ A4 dọc.",
                _ => "Giá trị trường không hợp lệ hoặc còn thiếu",
            },
        ),
        BillReason => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "BILL_REASON_REQUIRED",
            "Cần nhập lý do từ 1 đến 500 ký tự",
        ),
        TransferDuplicate => (
            StatusCode::CONFLICT,
            "TRANSFER_CODE_DUPLICATE",
            "Mã giao dịch đã được sử dụng. Hãy kiểm tra lại trước khi thu hoặc hoàn tiền.",
        ),
        BillTransaction => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "BILL_TRANSACTION_REQUIRED",
            "Chuyển khoản cần mã 1–100 ký tự có chữ hoặc số, không chứa ký tự điều khiển; tiền mặt không có mã",
        ),
        BillAmount => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "BILL_AMOUNT_INVALID",
            "Số tiền không hợp lệ, vượt giới hạn hoặc vượt số được phép",
        ),
        BillFullAmount => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "BILL_FULL_AMOUNT_REQUIRED",
            "Phải thu đủ một lần đúng số tiền sau giảm giá",
        ),
        BillService => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "BILL_SERVICE_INVALID",
            "Kiểm tra danh sách, mã và tên dịch vụ, không chọn trùng",
        ),
        BillLocked => (
            StatusCode::CONFLICT,
            "BILL_LOCKED",
            "Không thể thao tác ở trạng thái hiện tại. Hãy tải lại để kiểm tra phiếu",
        ),
        BillCheck => (
            StatusCode::CONFLICT,
            "BILL_CHECK_REQUIRED",
            "Số liệu chưa xác định. Cần kiểm tra phiếu trước khi thao tác",
        ),
        BillPrintReplay => (
            StatusCode::CONFLICT,
            "BILL_PRINT_REPLAY",
            "Lần in này đã được cấp. Hãy tải lại và chọn in lại nếu cần",
        ),
        Print(code) => (
            StatusCode::CONFLICT,
            code,
            match code {
                "KSK_FORM03_AGE" => {
                    "Mẫu 03 bản tạm cần ngày sinh trên danh sách đoàn và thành viên đủ 18 tuổi tại ngày tiếp nhận."
                }
                "KSK_FORM03_SOURCE" => {
                    "Có thông tin không phù hợp trong tên trên hồ sơ nguồn. Cần kiểm tra lại trước khi in Mẫu 03."
                }
                "KSK_FORM03_PAGE_SET" => {
                    "Bộ Mẫu 03 phải có đủ bốn trang cùng mã. Không có bản in mới được cấp."
                }
                "KSK_FORM03_PRINT_TEXT" => {
                    "Mẫu 03 có ký tự trong tên không thể hiển thị nguyên vẹn bằng phông chữ PDF. Cần đối chiếu tên trong hồ sơ hoặc bản đã cấp. Không có bản in mới được cấp."
                }
                "PRINT_CHANGED" => "Chứng từ hoặc lượt in đã thay đổi. Hãy xem trước lại.",
                "PRINT_TOO_LONG" => {
                    "Chứng từ vượt số trang cho phép. Không có bản in nào được cấp."
                }
                _ => "Chứng từ chưa được chốt hoặc không đủ điều kiện in.",
            },
        ),
        Imaging(code) => match code {
            "ECG_SIZE_LIMIT" => (
                StatusCode::PAYLOAD_TOO_LARGE,
                code,
                "Mỗi PDF điện tim tối đa 5 MiB (5.242.880 byte).",
            ),
            "ECG_PAGE_LIMIT" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Mỗi PDF điện tim tối đa 20 trang.",
            ),
            "ECG_FILE_LIMIT" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Mỗi phiếu điện tim tối đa 3 tệp PDF.",
            ),
            "ECG_ONLY" => (
                StatusCode::CONFLICT,
                code,
                "Chỉ được tải PDF lên phiếu điện tim đã thực hiện.",
            ),
            "ECG_LOCKED" => (
                StatusCode::CONFLICT,
                code,
                "Phiếu đã gửi duyệt, không được bổ sung tệp điện tim.",
            ),
            "ECG_INVALID_PDF" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Chọn tệp PDF điện tim nguyên vẹn, không mật khẩu và đúng định dạng.",
            ),
            "ECG_UNSAFE_PDF" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Không nhận PDF mã hóa, có mã lệnh, hành động hoặc tệp nhúng.",
            ),
            "IMAGING_IMAGE_LIMIT" => (
                StatusCode::PAYLOAD_TOO_LARGE,
                code,
                "Ảnh vượt giới hạn kích thước, dung lượng hoặc số ảnh của chỉ định",
            ),
            "IMAGING_INVALID_IMAGE" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Chỉ nhận ảnh JPEG/PNG hợp lệ, đúng loại khai báo, không có dữ liệu nối thêm",
            ),
            "IMAGING_NOT_ELIGIBLE" => (
                StatusCode::CONFLICT,
                code,
                "Chỉ làm CĐHA trên chỉ định đúng loại và đã thực hiện",
            ),
            "IMAGING_TEMPLATE_CHANGED" => (
                StatusCode::CONFLICT,
                code,
                "Mẫu CĐHA đã thay đổi. Hãy tải lại để chọn mẫu hiện hành",
            ),
            "IMAGING_TEMPLATE_MISSING" => (
                StatusCode::CONFLICT,
                code,
                "Chưa có mẫu CĐHA phù hợp được nạp ở máy chủ",
            ),
            "IMAGING_INCOMPLETE" => (
                StatusCode::UNPROCESSABLE_ENTITY,
                code,
                "Cần kết luận, mục bắt buộc và ít nhất một ảnh hợp lệ để gửi duyệt",
            ),
            "IMAGING_INTEGRITY" => (
                StatusCode::CONFLICT,
                code,
                "Ảnh thiếu hoặc sai SHA-256. Không thể dùng ảnh này",
            ),
            "IMAGING_SELF_APPROVAL" => (
                StatusCode::FORBIDDEN,
                code,
                "Cần bác sĩ khác người soạn hoặc điều chỉnh để duyệt phiếu",
            ),
            _ => (
                StatusCode::SERVICE_UNAVAILABLE,
                code,
                "Máy chủ chưa sẵn sàng xử lý ảnh CĐHA",
            ),
        },
        LabSelfApprove => (
            StatusCode::FORBIDDEN,
            "LAB_SELF_APPROVAL",
            "Bác sĩ không thể duyệt kết quả mình đã nhập hoặc điều chỉnh",
        ),
        LabNotPerformed => (
            StatusCode::CONFLICT,
            "LAB_NOT_PERFORMED",
            "Chỉ nhập và duyệt kết quả khi chỉ định đã thực hiện",
        ),
        ExamLocked => (
            StatusCode::CONFLICT,
            "EXAM_LOCKED",
            "Phiếu đã khóa hoặc lượt không phù hợp. Hãy kiểm tra trạng thái phiếu khám",
        ),
        MissingRecord => (
            StatusCode::NOT_FOUND,
            "RECORD_NOT_FOUND",
            "Không tìm thấy bệnh nhân hoặc lượt khám",
        ),
        Stale => (
            StatusCode::CONFLICT,
            "STALE_VERSION",
            "Dữ liệu đã thay đổi. Hãy tải lại trước khi sửa",
        ),
        DuplicatePatients { .. } => (
            StatusCode::CONFLICT,
            "DUPLICATE_PATIENT",
            "Cảnh báo trùng hồ sơ. Kiểm tra lại danh sách trước khi xác nhận. Nếu danh sách trống, bỏ xác nhận cũ và thử lại",
        ),
        NotVisitOwner => (
            StatusCode::FORBIDDEN,
            "khong_phai_chu_luot",
            "Bạn không phải bác sĩ phụ trách lượt khám này",
        ),
        RxExamRequired => (
            StatusCode::CONFLICT,
            "RX_EXAM_REQUIRED",
            "Lưu nháp phiếu khám trước khi kê đơn",
        ),
        RxLine { code, .. } => (
            if code == "RX_INGREDIENTS_MISSING" {
                StatusCode::CONFLICT
            } else {
                StatusCode::BAD_REQUEST
            },
            code,
            match code {
                "RX_INGREDIENTS_MISSING" => {
                    "Danh mục thiếu hoặc chưa xác minh hoạt chất. Cần sửa danh mục trước khi lưu"
                }
                "RX_DRUG_NOT_FOUND" => "Thuốc không có trong danh mục",
                "RX_DUPLICATE_DRUG" => "Không được lặp thuốc trong cùng một đơn",
                _ => "Nhập liều dùng và số lượng hợp lệ cho dòng thuốc",
            },
        ),
        RxOverrideReason => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "RX_OVERRIDE_REASON",
            "Cần nhập lý do xác nhận lưu vượt cảnh báo dị ứng",
        ),
        RxAllergy { outcome, .. } => (
            StatusCode::CONFLICT,
            outcome,
            match outcome {
                "RX_ALLERGY_UNKNOWN" => "Dị ứng chưa xác định. Chưa lưu đơn thuốc",
                "RX_ALLERGY_REVIEW_REQUIRED" => {
                    "Cần đối chiếu ghi nhận dị ứng với đơn và xác nhận trước khi lưu"
                }
                "RX_ALLERGY_MATCH" => {
                    "Đơn có thuốc hoặc hoạt chất trùng thông tin dị ứng. Chưa lưu đơn"
                }
                _ => "Xác nhận không còn hiệu lực. Kiểm tra lại đơn và thông tin dị ứng",
            },
        ),
        MissingCancelReason => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "CANCEL_REASON",
            "Cần nhập lý do hủy lượt khám",
        ),
        MissingTransferReason => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "INVALID_FIELD",
            "Cần nhập lý do chuyển lượt khám",
        ),
        CancelReason => (
            StatusCode::BAD_REQUEST,
            "CANCEL_REASON",
            "Cần lý do hủy từ 1 đến 500 ký tự",
        ),
        ActiveVisit(_) => (
            StatusCode::CONFLICT,
            "ACTIVE_VISIT",
            "Bệnh nhân đã có lượt đang hoạt động. Mở lượt hiện có để tiếp tục, hoàn tất hoặc hủy đúng quyền trước khi đăng ký mới",
        ),
        WrongTransition => (
            StatusCode::CONFLICT,
            "INVALID_TRANSITION",
            "Không thể chuyển trạng thái lượt khám theo thứ tự này",
        ),
        KeyRequired => (
            StatusCode::BAD_REQUEST,
            "IDEMPOTENCY_KEY_REQUIRED",
            "Cần một Idempotency-Key ngẫu nhiên gồm 32 đến 64 chữ số hệ 16",
        ),
        KeyConflict => (
            StatusCode::CONFLICT,
            "IDEMPOTENCY_CONFLICT",
            "Khóa chống gửi trùng đã dùng cho nội dung khác",
        ),
        AllergyDetails => (
            StatusCode::BAD_REQUEST,
            "ALLERGY_DETAILS",
            "Chỉ ghi chi tiết khi có dị ứng và khi đó phải ghi từ 1 đến 1000 ký tự",
        ),
        Invalid => (
            StatusCode::BAD_REQUEST,
            "INVALID_INPUT",
            "Dữ liệu không hợp lệ",
        ),
        Conflict => (StatusCode::CONFLICT, "CONFLICT", "Dữ liệu bị trùng"),
        Login => (
            StatusCode::UNAUTHORIZED,
            "LOGIN_FAILED",
            "Đăng nhập không thành công",
        ),
        Unauthorized => (
            StatusCode::UNAUTHORIZED,
            "INVALID_SESSION",
            "Phiên không hợp lệ",
        ),
        Forbidden => (
            StatusCode::FORBIDDEN,
            "FORBIDDEN",
            "Không có quyền thực hiện",
        ),
        NotFound => (
            StatusCode::NOT_FOUND,
            "USER_NOT_FOUND",
            "Không tìm thấy người dùng",
        ),
        IntegrityFailed => return integrity_gate::blocked(false, None),
        Unavailable => (
            StatusCode::SERVICE_UNAVAILABLE,
            "UNAVAILABLE",
            "Dịch vụ chưa sẵn sàng",
        ),
        NotImplemented => (
            StatusCode::NOT_IMPLEMENTED,
            "NOT_IMPLEMENTED",
            "Chưa triển khai nghiệp vụ",
        ),
    };
    let mut body = json!({"code":code,"status":status.as_u16(),"message":message});
    match e {
        SaleLine {
            drug_code, field, ..
        } => {
            body["drug_code"] = json!(drug_code);
            body["field"] = json!(field);
        }
        SettlementDay => body["field"] = json!("day"),
        SettlementReason | BillReason => body["field"] = json!("reason"),
        SettlementAmount(field) | SettlementReference(field) => body["field"] = json!(field),
        BillTransaction | TransferDuplicate => body["field"] = json!("transaction_code"),
        BillAmount | BillFullAmount => body["field"] = json!("amount"),
        StockShortage => body["field"] = json!("quantity"),
        StockStale => body["field"] = json!("version"),
        StockDuplicate => body["field"] = json!("document"),
        StockReversed => body["field"] = json!("original_id"),
        Catalog { field, line, .. } => {
            body["field"] = json!(field);
            if let Some(line) = line {
                body["line"] = json!(line);
            }
        }
        StockUnverified => body["field"] = json!("drug_code"),
        StockUnit => body["field"] = json!("unit"),
        StockInvalid(field) | Field(field) => body["field"] = json!(field),
        AdministrativeField(field) | AppointmentField(field) => body["field"] = json!(field),
        GroupExam(field)
            if !field.is_empty() && field.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') =>
        {
            body["field"] = json!(field);
        }
        GroupRoster(errors) => body["errors"] = errors,
        RxOverrideReason => body["field"] = json!("override_reason"),
        RxLine { line, field, .. } => {
            body["line"] = json!(line);
            body["field"] = json!(field);
        }
        RxAllergy { warning, .. } => {
            body["allergy_state"] = warning["allergy_state"].clone();
            body["allergy"] = warning["allergy"].clone();
            body["review_items"] = warning["review_items"].clone();
            body["blocking_lines"] = warning["blocking_lines"].clone();
            body["confirmation_token"] = warning["confirmation_token"].clone();
            body["review_confirmation_token"] = warning["review_confirmation_token"].clone();
        }
        MissingTransferReason => body["field"] = json!("reason"),
        ActiveVisit(visit) => body["active_visit"] = visit,
        DuplicatePatients {
            candidates,
            confirmation,
        } => {
            body["candidates"] = Value::Array(candidates);
            body["confirmation_token"] = json!(confirmation);
        }
        _ => {}
    }
    (status, Json(body)).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    username: String,
    password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewUser {
    username: String,
    display_name: String,
    password: String,
    roles: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PasswordChange {
    current_password: String,
    new_password: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    id: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    id: i64,
    display_name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    id: i64,
    roles: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetPassword {
    id: i64,
    new_password: String,
}

fn parse<T: DeserializeOwned>(body: &Bytes) -> Result<T> {
    serde_json::from_slice(body).map_err(|_| Error::Invalid)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImagingAttachment {
    order_id: i64,
    data_base64: String,
    declared_mime: Option<String>,
    file_name: Option<String>,
}

async fn prepare_imaging_upload(p: ImagingAttachment) -> Result<store::clinic::imaging::Upload> {
    use crate::imaging_image;
    use sha2::{Digest, Sha256};
    static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let maximum = imaging_image::input_limit().map_err(Error::Imaging)?;
    if p.data_base64.len() > maximum.div_ceil(3) * 4 {
        return Err(Error::Imaging("IMAGING_IMAGE_LIMIT"));
    }
    let lease = DECODERS
        .try_acquire()
        .map_err(|_| Error::Imaging("IMAGING_BUSY"))?;
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        let invalid = || Error::Imaging("IMAGING_INVALID_IMAGE");
        let bytes = STANDARD.decode(p.data_base64).map_err(|_| invalid())?;
        let input_sha256 = hex::encode(Sha256::digest(&bytes));
        let sanitized = imaging_image::sanitize(&bytes).map_err(Error::Imaging)?;
        if p.declared_mime
            .as_deref()
            .is_some_and(|t| t != sanitized.source_mime)
        {
            return Err(invalid());
        }
        if let Some(name) = p.file_name {
            if name.chars().count() > 255 || name.contains(['\\', '/', '\0']) {
                return Err(invalid());
            }
            let mime = match name
                .rsplit_once('.')
                .map(|(_, suffix)| suffix.to_ascii_lowercase())
                .as_deref()
            {
                Some("jpg" | "jpeg") => "image/jpeg",
                Some("png") => "image/png",
                _ => return Err(invalid()),
            };
            if mime != sanitized.source_mime {
                return Err(invalid());
            }
        }
        Ok(store::clinic::imaging::Upload {
            order_id: p.order_id,
            mime: sanitized.mime,
            width: sanitized.width,
            height: sanitized.height,
            sha256: sanitized.sha256,
            input_sha256,
            bytes: sanitized.bytes,
        })
    })
    .await
    .map_err(|_| Error::Unavailable)?
}

fn profile(u: &User) -> Value {
    json!({"id":u.id,"username":u.username,"display_name":u.display_name,"roles":u.roles,"locked":u.locked})
}

async fn dispatch(
    url: &str,
    op: Endpoint,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
    ticket: Option<auth::CommitTicket>,
) -> Result<Value> {
    let permission = match op.access() {
        Access::Public if op == Login => {
            let c: Credentials = parse(&body)?;
            let mut client = store::connect(url).await.map_err(|_| Error::Unavailable)?;
            let token = auth::login_request(&mut client, &c.username, c.password, ticket).await?;
            return Ok(json!({"token":token}));
        }
        Access::Public => return Err(Error::Forbidden),
        Access::Required(permission) => permission,
    };
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let token = values
        .next()
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .ok_or(Error::Unauthorized)?;
    if values.next().is_some() {
        return Err(Error::Unauthorized);
    }
    let mut client = store::connect(url).await.map_err(|_| Error::Unavailable)?;
    // Fresh snapshots after waiting on K8 patient/catalog locks or the K16
    // posting fence (both ways into pending). Other Examine operations
    // retain the database isolation policy. One connection per request.
    if matches!(
        op,
        PrescriptionSave
            | PrintPreview
            | PrintIssue
            | PrintPaperChange
            | QueueProgress
            | ExamFinish
            | PractitionerEdit
            | ClinicProfileEdit
            | AdministrativePatch
            | ClsOrder
            | ClsPay
            | ClsPerform
            | ClsRequest
            | ClsDecide
            | AppointmentCreate
            | AppointmentReschedule
            | AppointmentCancel
            | AppointmentStatus
            | GroupExamCommand
            | ControlledStockPolicy
    ) {
        client
            .batch_execute("SET default_transaction_isolation TO 'read committed'")
            .await?;
    }
    let reporting = matches!(
        op,
        SettlementDay | SettlementReports | SettlementCorrections
    );
    let session = Session::begin_request(&mut client, token, permission, reporting, ticket).await?;
    let result = perform(&session, op, &uri, &headers, &body).await?;
    session.commit().await?;
    Ok(result)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditPatient {
    id: i64,
    version: i64,
    patient: store::clinic::PatientChanges,
    confirm_duplicates: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    q: String,
    after: Option<i64>,
    limit: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct History {
    patient_id: i64,
    before: Option<i64>,
    limit: Option<i64>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    patient_id: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enqueue {
    visit_id: i64,
    version: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    visit_id: i64,
    version: i64,
    status: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancellation {
    visit_id: i64,
    version: i64,
    status: String,
    reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    visit_id: i64,
    version: i64,
    doctor_id: i64,
    reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueFilter {
    date: Option<String>,
    status: Option<String>,
    after: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IcdFilter {
    q: Option<String>,
    parent: Option<String>,
    after: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExamFilter {
    visit_id: i64,
    revision: Option<i64>,
}
fn key(headers: &HeaderMap) -> Result<&str> {
    let mut values = headers.get_all("idempotency-key").iter();
    let value = values
        .next()
        .and_then(|v| v.to_str().ok())
        .ok_or(Error::KeyRequired)?;
    if values.next().is_some() {
        return Err(Error::KeyRequired);
    }
    Ok(value)
}
fn query<T: DeserializeOwned>(uri: &Uri) -> Result<T> {
    Query::<T>::try_from_uri(uri)
        .map(|q| q.0)
        .map_err(|_| Error::Invalid)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DrugFilter {
    q: Option<String>,
    after: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BillingFilter {
    visit_id: Option<i64>,
    status: Option<String>,
    after: Option<i64>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrescriptionFilter {
    visit_id: i64,
}

async fn perform(
    session: &Session<'_>,
    op: Endpoint,
    uri: &Uri,
    headers: &HeaderMap,
    body: &Bytes,
) -> Result<Value> {
    use store::clinic::{Creation, sales, settlement, stock};
    match op {
        ControlledStockQuery => return session.controlled_stock(parse(body)?).await,
        ControlledStockPolicy => {
            return session
                .create_record(key(headers)?, Creation::ControlledPolicy(parse(body)?))
                .await;
        }
        GroupExamQuery => return session.group_exam_query(parse(body)?).await,
        GroupExamCommand => {
            return session
                .group_exam_command(key(headers)?, parse(body)?)
                .await;
        }
        AppointmentList
        | AppointmentSearch
        | AppointmentPatients
        | AppointmentDetail
        | AppointmentCreate
        | AppointmentReschedule
        | AppointmentCancel
        | AppointmentStatus => {
            return appointments::perform(session, op, uri, headers, body).await;
        }
        Health | Login => return Err(Error::Forbidden),
        Current => return Ok(profile(session.current().await?)),
        Logout => session.logout().await?,
        Change => {
            let p: PasswordChange = parse(body)?;
            session.change(p.current_password, p.new_password).await?;
        }
        List => {
            return Ok(json!(
                session
                    .users()
                    .await?
                    .iter()
                    .map(profile)
                    .collect::<Vec<_>>()
            ));
        }
        Create => {
            let p: NewUser = parse(body)?;
            let id = session
                .create(&p.username, &p.display_name, p.password, &p.roles)
                .await?;
            return Ok(json!({"id":id}));
        }
        Edit => {
            let p: Name = parse(body)?;
            session.rename(p.id, &p.display_name).await?;
        }
        Lock | Unlock => {
            session
                .set_locked(parse::<Target>(body)?.id, op == Lock)
                .await?
        }
        Roles => {
            let p: Assignment = parse(body)?;
            session.roles(p.id, &p.roles).await?;
        }
        PractitionerRead => return session.practitioner(query(uri)?).await,
        PractitionerEdit => return session.save_practitioner(key(headers)?, parse(body)?).await,
        PractitionerList => return session.practitioners().await,
        ClinicProfileRead => return session.clinic_profile().await,
        ClinicProfileEdit => {
            return session
                .save_clinic_profile(key(headers)?, parse(body)?)
                .await;
        }
        Reset => {
            let p: ResetPassword = parse(body)?;
            session.reset(p.id, p.new_password).await?;
        }
        PrintPaperRead => return session.print_paper_defaults().await,
        PrintPaperChange => return session.change_print_paper_defaults(parse(body)?).await,
        PrintPreview | PrintIssue => {
            use crate::print_pdf::{Mark, render, validate_form03_text};
            use store::clinic::printing::{Issue, Kind, Target};
            let request: Option<Issue> = if op == PrintIssue {
                Some(parse(body)?)
            } else {
                None
            };
            let target = if let Some(r) = &request {
                Target {
                    kind: r.kind,
                    id: r.id,
                    paper: r.paper.clone(),
                }
            } else {
                query(uri)?
            };
            let appointment = matches!(target.kind, Kind::Appointment);
            let (packet, form03) = session
                .document_print(
                    target,
                    request,
                    validate_form03_text,
                    |doc, paper, code, count, issued_at| {
                        let (mark, heading) = if let Some(at) = issued_at {
                            (
                                if count > 1 {
                                    Mark::Reprint
                                } else {
                                    Mark::Original
                                },
                                format!("Lượt in {count} · {at} · Giờ Việt Nam"),
                            )
                        } else {
                            (Mark::Preview, format!("Xem trước · Đã cấp {count} lượt in"))
                        };
                        render(doc, paper, mark, &heading, Some(code))
                    },
                )
                .await?;
            let (mark, heading) = if let Some(at) = &packet.printed_at {
                (
                    if packet.count > 1 {
                        Mark::Reprint
                    } else {
                        Mark::Original
                    },
                    if appointment {
                        format!(
                            "Lượt in {} · Ngày cấp giấy: {} · Giờ Việt Nam",
                            packet.count, at
                        )
                    } else {
                        format!("Lượt in {} · {} · Giờ Việt Nam", packet.count, at)
                    },
                )
            } else {
                (
                    Mark::Preview,
                    if let Some(day) = &packet.appointment_preview_day {
                        format!("Ngày cấp dự kiến: {day} · Đã cấp {} lượt in", packet.count)
                    } else {
                        format!("Xem trước · Đã cấp {} lượt in", packet.count)
                    },
                )
            };
            let (bytes, set_code) = if let Some(form03) = form03 {
                (form03.rendered, Some(form03.set_code))
            } else {
                (
                    render(&packet.document, packet.paper, mark, &heading, None)?,
                    None,
                )
            };
            let mut reply = json!({"media_type":"application/pdf","data_base64":STANDARD.encode(bytes),
                "print_count":packet.count,"preview_version":packet.preview_version,"paper":packet.paper,
                "issued":packet.printed_at.is_some(),"reprint":packet.printed_at.is_some() && packet.count>1,
                "visit_cancelled":packet.document.visit_cancelled,
                "appointment_cancelled":packet.document.appointment_cancelled});
            if let Some(code) = set_code {
                reply["form03_set_code"] = json!(code);
            }
            return Ok(reply);
        }
        CatalogList => return session.catalogs(query(uri)?).await,
        CatalogVersions => return session.catalog_versions(query(uri)?).await,
        UltrasoundSettings => return session.ultrasound_settings().await,
        ChangeUltrasoundSettings => {
            use store::clinic::imaging::Command;
            return session
                .create_record(
                    key(headers)?,
                    Creation::Imaging(Command::Settings(parse(body)?)),
                )
                .await;
        }
        ImagingOrders => return session.imaging_orders(query(uri)?).await,
        ImagingOrder => return session.imaging_order(query(uri)?).await,
        ImagingView => {
            let inspected = session.imaging_image(query(uri)?).await?;
            return Ok(match inspected.bytes {
                Some(bytes) => {
                    json!({"integrity":"verified","image":inspected.image,"data_base64":STANDARD.encode(bytes)})
                }
                None => json!({"integrity":"corrupt","image":inspected.image}),
            });
        }
        EcgFile => return session.ecg_file(query(uri)?).await,
        ImagingUpload | ImagingSave | ApproveImaging | EcgUpload => {
            use store::clinic::imaging::Command;
            let key = key(headers)?;
            let command = match op {
                EcgUpload => Command::Ecg(ecg_pdf::prepare(parse(body)?).await?),
                ImagingUpload => Command::Upload(prepare_imaging_upload(parse(body)?).await?),
                ImagingSave => Command::Report(parse(body)?),
                ApproveImaging => Command::Approve(parse(body)?),
                _ => unreachable!(),
            };
            return session.create_record(key, Creation::Imaging(command)).await;
        }
        LabOrders => return session.lab_orders(query(uri)?).await,
        LabOrder => return session.lab_order(query(uri)?).await,
        LabEnter | ApproveLab => {
            use store::clinic::lab::Command;
            let cmd = if op == LabEnter {
                Command::Enter(parse(body)?)
            } else {
                Command::Approve(parse(body)?)
            };
            return session
                .create_record(key(headers)?, Creation::Lab(cmd))
                .await;
        }
        ClsAvailable => return session.cls_available(query(uri)?).await,
        ClsOrders => return session.cls_orders(query(uri)?).await,
        ClsAdjustments => return session.cls_adjustments(query(uri)?).await,
        ClsOrder | ClsPay | ClsPerform | ClsRequest | ClsDecide => {
            use store::clinic::cls::Command;
            let command = match op {
                ClsOrder => Command::Order(parse(body)?),
                ClsPay => Command::Pay(parse(body)?),
                ClsPerform => Command::Perform(parse(body)?),
                ClsRequest => Command::Request(parse(body)?),
                ClsDecide => Command::Decide(parse(body)?),
                _ => unreachable!(),
            };
            return session
                .create_record(key(headers)?, Creation::Cls(command))
                .await;
        }
        Icd => {
            let p: IcdFilter = query(uri)?;
            return session
                .icd(p.q.as_deref(), p.parent.as_deref(), p.after.as_deref())
                .await;
        }
        Drugs => {
            let p: DrugFilter = query(uri)?;
            return session.drugs(p.q.as_deref(), p.after.as_deref()).await;
        }
        PrescriptionRead => {
            return session
                .read_prescription(query::<PrescriptionFilter>(uri)?.visit_id)
                .await;
        }
        PrescriptionSave => return session.save_prescription(parse(body)?).await,
        ExamRead => {
            let p: ExamFilter = query(uri)?;
            return session.read_exam(p.visit_id, p.revision).await;
        }
        ExamSave => return session.save_exam(parse(body)?).await,
        ExamFinish => {
            return session
                .create_record(key(headers)?, Creation::Finish(parse(body)?))
                .await;
        }
        ExamCorrect => {
            return session
                .create_record(key(headers)?, Creation::Correct(parse(body)?))
                .await;
        }
        PatientRead => return session.patient(query::<Target>(uri)?.id).await,
        AdministrativeGet => return session.administrative(query::<Target>(uri)?.id).await,
        AdministrativePatch => {
            return session
                .patch_administrative(key(headers)?, parse(body)?)
                .await;
        }
        PatientSearch => {
            let p: Search = parse(body)?;
            return session.search(&p.q, p.after, p.limit).await;
        }
        PatientEdit => {
            let p: EditPatient = parse(body)?;
            return session
                .edit_patient(p.id, p.version, p.patient, p.confirm_duplicates.as_deref())
                .await;
        }
        AllergyRead => {
            let p: History = query(uri)?;
            return session.history(p.patient_id, p.before, p.limit).await;
        }
        PatientCreate | VisitRegister | AllergyAppend | QueueEnter => {
            let command = match op {
                PatientCreate => Creation::Patient(parse(body)?),
                VisitRegister => Creation::Visit(parse::<Register>(body)?.patient_id),
                AllergyAppend => Creation::Assessment(parse(body)?),
                QueueEnter => {
                    let p: Enqueue = parse(body)?;
                    Creation::Enqueue {
                        visit_id: p.visit_id,
                        version: p.version,
                    }
                }
                _ => return Err(Error::Forbidden),
            };
            return session.create_record(key(headers)?, command).await;
        }
        VisitRead => return session.visit(query::<Target>(uri)?.id).await,
        VisitCancel => {
            let p: Cancellation = parse(body)?;
            if p.status != "cancelled" {
                return Err(Error::WrongTransition);
            }
            return session
                .cancel_visit(p.visit_id, p.version, p.reason.as_deref())
                .await;
        }
        VisitTransfer => {
            let p: Transfer = parse(body)?;
            return session
                .transfer_visit(p.visit_id, p.version, p.doctor_id, p.reason.as_deref())
                .await;
        }
        QueueProgress => {
            let p: Transition = parse(body)?;
            return session.examine(p.visit_id, p.version, &p.status).await;
        }
        QueueRead => {
            let p: QueueFilter = query(uri)?;
            return session
                .queue(
                    p.date.as_deref(),
                    p.status.as_deref(),
                    p.after.as_deref(),
                    p.limit,
                )
                .await;
        }
        SettlementDay => return session.settlement_day(query(uri)?).await,
        SettlementReports => return session.settlement_reports(query(uri)?).await,
        SettlementCorrections => return session.settlement_corrections(query(uri)?).await,
        AssignCashier | Handover | MatchTransfer | ReturnHandover | CloseDay | CorrectReceipt => {
            let command = match op {
                AssignCashier => settlement::Command::Assign(parse(body)?),
                Handover => settlement::Command::Handover(parse(body)?),
                MatchTransfer => settlement::Command::Match(parse(body)?),
                ReturnHandover => settlement::Command::Return(parse(body)?),
                CloseDay => settlement::Command::Close(parse(body)?),
                CorrectReceipt => settlement::Command::Correct(parse(body)?),
                _ => return Err(Error::Forbidden),
            };
            return session
                .create_record(key(headers)?, Creation::Settlement(command))
                .await;
        }
        SalePrices => return session.drug_prices().await,
        SaleOrders => return session.sale_orders(query(uri)?).await,
        SaleReceipts => return session.sale_receipts(query(uri)?).await,
        SaleReturns => return session.sale_returns(query(uri)?).await,
        SaleDisposals => return session.disposals().await,
        SalePreview => return session.preview_sale(parse(body)?).await,
        SalePublish => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Prices(parse(body)?)),
                )
                .await;
        }
        SalePay => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Pay(parse(body)?)),
                )
                .await;
        }
        SaleDiscount => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Discount(parse(body)?)),
                )
                .await;
        }
        SaleRequest => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Request(parse(body)?)),
                )
                .await;
        }
        SaleApprove => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Approve(parse(body)?)),
                )
                .await;
        }
        SaleReject => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Reject(parse(body)?)),
                )
                .await;
        }
        SaleCancel => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Cancel(parse(body)?)),
                )
                .await;
        }
        SalePrint => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Print(parse(body)?)),
                )
                .await;
        }
        SaleDispose => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Sale(sales::Command::Dispose(parse(body)?)),
                )
                .await;
        }
        Available => return session.available(query(uri)?).await,
        Lots | Alerts => return session.lots(query(uri)?, op == Alerts).await,
        Ledger => return session.ledger(query(uri)?).await,
        Requests => return session.requests(query(uri)?).await,
        Preview => return session.preview(parse(body)?).await,
        Receive | Issue | RequestChange | ApproveChange => {
            let command = match op {
                Receive => stock::Command::Receive(parse(body)?),
                Issue => stock::Command::Issue(parse(body)?),
                RequestChange => stock::Command::Request(parse(body)?),
                ApproveChange => stock::Command::Approve(parse(body)?),
                _ => return Err(Error::Forbidden),
            };
            return session
                .create_record(key(headers)?, Creation::Stock(command))
                .await;
        }
        Prices => return session.prices().await,
        Bills => {
            let f: BillingFilter = query(uri)?;
            return session
                .bills(f.visit_id, f.status.as_deref(), f.after, f.limit)
                .await;
        }
        PublishPrices => {
            return session
                .create_record(key(headers)?, Creation::Prices(parse(body)?))
                .await;
        }
        Billing(action) => {
            return session
                .create_record(
                    key(headers)?,
                    Creation::Bill(Command {
                        action,
                        request: parse(body)?,
                    }),
                )
                .await;
        }
        // Legacy K1 placeholders are not alternate paths into the billing ledger.
        DebtRead | DebtWrite | ApproveDiscount => return Err(Error::NotImplemented),
    }
    Ok(json!({"ok":true}))
}

#[test]
fn every_route_has_an_explicit_policy() {
    let mut keys = std::collections::HashSet::new();
    for &(method, path, op) in ROUTES {
        assert!(keys.insert((format!("{method:?}"), path)));
        let expected = match path {
            "group-exam/query" | "group-exam/command" => Access::Required(Permission::GroupExam),
            "appointments"
            | "appointments/search"
            | "appointments/patients"
            | "appointments/{id}"
            | "appointments/{id}/reschedule"
            | "appointments/{id}/cancel"
            | "appointments/{id}/status" => Access::Required(Permission::ManageAppointments),
            "printing/preview" | "printing/issue" => Access::Required(Permission::Session),
            "printing/paper-defaults" | "imaging/ultrasound-settings" => {
                Access::Required(Permission::ProfileManage)
            }
            "catalogs" | "catalogs/versions" => Access::Required(Permission::CatalogRead),
            "imaging/orders" | "imaging/order" | "imaging/image" | "imaging/images"
            | "imaging/reports" | "imaging/ecg" | "imaging/ecg-file" => {
                Access::Required(Permission::ImagingEntry)
            }
            "imaging/approve" => Access::Required(Permission::ImagingApprove),
            "lab/order" | "lab/orders" | "lab/results" => Access::Required(Permission::LabEntry),
            "lab/approve" => Access::Required(Permission::LabApprove),
            "cls/orders" if method == MethodFilter::GET => Access::Required(Permission::ClsRead),
            "cls/available" | "cls/orders" | "cls/perform" => Access::Required(Permission::Examine),
            "cls/payments" => Access::Required(Permission::Reception),
            "cls/adjustments" => Access::Required(Permission::ClsRead),
            "cls/adjustments/decide" => Access::Required(Permission::BillManage),
            "icd" | "drugs" | "prescriptions" | "exams" | "exams/finish" | "exams/corrections" => {
                Access::Required(Permission::Examine)
            }
            "settlement" | "settlement/match" => Access::Required(Permission::BillRead),
            "settlement/handover" => Access::Required(Permission::Reception),
            "settlement/assign"
            | "settlement/reports"
            | "settlement/corrections"
            | "settlement/return"
            | "settlement/close"
            | "settlement/correct" => Access::Required(Permission::BillManage),
            "drug-sales/prices" if method == MethodFilter::GET => {
                Access::Required(Permission::StockAvailable)
            }
            "drug-sales/orders" => Access::Required(Permission::BillRead),
            "drug-sales/receipts" => Access::Required(Permission::BillRead),
            "drug-sales/returns" => Access::Required(Permission::BillRead),
            "drug-sales/disposals" => Access::Required(Permission::StockRead),
            "drug-sales/preview" => Access::Required(Permission::BillRead),
            "drug-sales/prices" => Access::Required(Permission::BillManage),
            "drug-sales/pay" => Access::Required(Permission::Reception),
            "drug-sales/discount" => Access::Required(Permission::BillManage),
            "drug-sales/request" => Access::Required(Permission::Reception),
            "drug-sales/approve" => Access::Required(Permission::BillManage),
            "drug-sales/reject" => Access::Required(Permission::BillManage),
            "drug-sales/cancel" => Access::Required(Permission::BillManage),
            "drug-sales/print" => Access::Required(Permission::Reception),
            "drug-sales/dispose" => Access::Required(Permission::StockWrite),
            "stock/available" => Access::Required(Permission::StockAvailable),
            "stock/lots" | "stock/alerts" | "stock/ledger" | "stock/requests" => {
                Access::Required(Permission::StockRead)
            }
            "stock/receive" | "stock/preview" | "stock/issue" | "stock/request" => {
                Access::Required(Permission::StockWrite)
            }
            "stock/approve" | "controlled-stock/policy" => {
                Access::Required(Permission::StockApprove)
            }
            "controlled-stock/query" => Access::Required(Permission::StockRead),
            "health" | "login" => Access::Public,
            "session" | "password" | "logout" => Access::Required(Permission::Session),
            "queue" if method == MethodFilter::GET => Access::Required(Permission::ReadQueue),
            "patients" | "visits" if method == MethodFilter::GET => {
                Access::Required(Permission::ClinicRead)
            }
            "patients/search" => Access::Required(Permission::ClinicRead),
            "patients/administrative" if method == MethodFilter::PATCH => {
                Access::Required(Permission::Reception)
            }
            "patients/administrative" => Access::Required(Permission::AdministrativeRead),
            "patients/allergies" => Access::Required(Permission::Clinical),
            "visits" if method == MethodFilter::PATCH => Access::Required(Permission::CancelVisit),
            "visits/transfer" => Access::Required(Permission::TransferVisit),
            "queue" if method == MethodFilter::PATCH => Access::Required(Permission::Examine),
            "patients" | "visits" | "queue" => Access::Required(Permission::Reception),
            "billing/prices" if method == MethodFilter::GET => {
                Access::Required(Permission::PriceRead)
            }
            "billing" => Access::Required(Permission::BillRead),
            "billing/prices" | "billing/cancel" | "billing/discount" | "billing/refund"
            | "billing/no-charge" => Access::Required(Permission::BillManage),
            "billing/select" | "billing/pay" | "billing/print" => {
                Access::Required(Permission::Reception)
            }
            "debts" => Access::Required(Permission::Debt),
            "discounts/approve" => Access::Required(Permission::Discount),
            "users" | "users/lock" | "users/unlock" | "users/roles" | "users/reset-password" => {
                Access::Required(Permission::Admin)
            }
            "users/practitioner" | "practitioners" | "clinic-profile" => {
                Access::Required(Permission::ProfileManage)
            }
            _ => panic!("Missing policy for {path}"),
        };
        assert_eq!(op.access(), expected);
    }
    assert_eq!(keys.len(), 127);
}

#[tokio::test]
async fn undeclared_route_is_blocked_before_handler() {
    use tower::ServiceExt;
    let router = Router::new()
        .route(
            "/api/v2/unlisted",
            axum::routing::get(|| async { StatusCode::OK }),
        )
        .route_layer(middleware::from_fn(require_declaration));
    let req = Request::builder()
        .uri("/api/v2/unlisted")
        .body(axum::body::Body::empty())
        .unwrap();
    assert_eq!(
        router.oneshot(req).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
}
