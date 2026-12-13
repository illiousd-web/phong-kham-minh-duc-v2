using System.Globalization;
using System.Text;
using System.Text.Json;

namespace MinhDuc.Core;

/// <summary>One editor per visit on the UI thread. No timer, persistence, background retry or shared prompts.</summary>
public sealed class PrescriptionEditor(ClinicApi api, long visitId)
{
    private readonly List<RxLine> rows = [];
    private readonly Dictionary<(int, string), string> errors = [];
    private string? pendingToken;
    private bool confirmedPendingRefresh;
    private string catalogNotice = "";
    public event Action? Changed;
    public IReadOnlyList<RxLine> Lines => rows.AsReadOnly();
    public IReadOnlyList<Drug> Catalog { get; private set; } = [];
    public string? Next { get; private set; }
    public RxWarning? Warning { get; private set; }
    public string ErrorAt(int index, string field) => errors.GetValueOrDefault((index, field), "");
    public bool Loaded { get; private set; }
    public bool Dirty { get; private set; }
    public bool Busy { get; private set; }
    public bool NeedsReload { get; private set; }
    public bool Completed => Loaded && Visit.Status == "completed";
    public bool CanEdit => Loaded && !Completed && !Busy && !NeedsReload;
    public bool CanSave => CanEdit && Dirty && Warning is null;
    public Visit Visit { get; private set; } = null!;
    public Patient Patient { get; private set; } = null!;
    public string DoctorName { get; private set; } = "";
    public long Version { get; private set; }
    public string Status { get; private set; } = "";

    public void DismissWarning()
    {
        ClearPrompt();
        Changed?.Invoke();
    }

    private void ClearPrompt()
    {
        pendingToken = null;
        Warning = null;
    }

    public void Add(Drug drug)
    {
        if (!CanEdit || !Catalog.Contains(drug)) return;
        rows.Add(new(drug, "", ""));
        Edited();
    }

    public void Remove(int index)
    {
        if (!CanEdit || !InRange(index)) return;
        rows.RemoveAt(index);
        Edited();
    }

    public void Move(int from, int to)
    {
        if (!CanEdit || !InRange(from) || !InRange(to) || from == to) return;
        var item = rows[from];
        rows.RemoveAt(from);
        rows.Insert(to, item);
        Edited();
    }

    public void Replace(int index, Drug drug)
    {
        if (!CanEdit || !InRange(index) || !Catalog.Contains(drug)) return;
        // A different product must not inherit the old product's dosing instruction.
        rows[index] = new(drug, "", "");
        Edited();
    }

    public void SetDosage(int index, string value)
    {
        if (!CanEdit || !InRange(index) || value == rows[index].Dosage) return;
        rows[index] = rows[index] with { Dosage = value };
        Edited(index, "dosage");
    }

    public void SetQuantity(int index, string value)
    {
        if (!CanEdit || !InRange(index) || value == rows[index].Quantity) return;
        rows[index] = rows[index] with { Quantity = value };
        Edited(index, "quantity");
    }

    private bool InRange(int index) => index >= 0 && index < rows.Count;

    private void Edited(int index = -1, string field = "")
    {
        ClearPrompt();
        Dirty = true;
        if (index < 0) errors.Clear();
        else errors.Remove((index, field));
        Status = "Chưa lưu · Thay đổi chỉ có trong bộ nhớ.";
        Changed?.Invoke();
    }

    // Caller asks before replacing a draft. Commit the entire GET sequence together, even on refresh.
    public Task LoadAsync(CancellationToken ct) => RunAsync("Đang tải đơn…", () => ReadAsync(ct));

    private async Task ReadAsync(CancellationToken ct)
    {
        var visit = await api.VisitAsync(visitId, ct);
        var user = api.User;
        if (visit.Id != visitId || visit.PatientId <= 0 || visit.Version <= 0) throw new JsonException();
        if (!user.Roles.Contains("doctor") || visit.DoctorId != user.Id)
            throw new ClinicProblem(403, new ApiProblem { Code = "khong_phai_chu_luot" });
        if (visit.Status is not ("in_progress" or "completed"))
            throw new ClinicProblem(409, new ApiProblem { Code = "EXAM_LOCKED" });

        ExamRead exam;
        try { exam = await api.ReadExamAsync(visitId, ct); }
        catch (ClinicProblem e) when (e.Status == 404 && e.Problem?.Code == "RECORD_NOT_FOUND")
        {
            throw new ClinicProblem(409, new ApiProblem { Code = "RX_EXAM_REQUIRED" });
        }
        var completed = exam.State == "completed";
        if (exam.Data?.Patient is not { } header ||
            (completed ? exam.Revision <= 0 || exam.DoctorId != user.Id
                       : exam.State != "draft" || exam.Version <= 0 || visit.Status != "in_progress" || Completed))
            throw new JsonException();
        var patient = await api.PatientAsync(visit.PatientId, ct);
        if (patient.Id != visit.PatientId || patient.Allergy is null || string.IsNullOrWhiteSpace(header.Code) ||
            patient.Code != header.Code) throw new JsonException();
        _ = ClinicRules.AllergyLabel(patient.Allergy.State);
        if (completed)
        {
            visit = visit with { Status = "completed", ServiceDate = header.ServiceDate };
            patient = patient with { FullName = header.FullName, BirthDate = header.BirthDate };
        }

        RxRead? rx;
        try { rx = await api.ReadPrescriptionAsync(visitId, ct); }
        catch (ClinicProblem e) when (Version == 0 && e.Status == 404 && e.Problem?.Code == "RECORD_NOT_FOUND")
        {
            // Only the prescription GET can mean "no order"; a completed visit still cannot create one.
            rx = null;
        }
        if (rx is not null && (rx.VisitId != visitId || rx.Version <= 0 || rx.Version < Version ||
            rx.Items is not { Length: > 0 })) throw new JsonException();
        var page = await PageAsync("", null, ct);
        var loaded = new List<RxLine>();
        foreach (var item in rx?.Items ?? [])
        {
            if (item is null || string.IsNullOrWhiteSpace(item.DrugCode) || string.IsNullOrWhiteSpace(item.Name) ||
                item.Dosage is null) throw new JsonException();
            var current = page.Items.FirstOrDefault(d => d.Code == item.DrugCode)
                ?? await FindDrugAsync(item.DrugCode, ct);
            var drug = new Drug(item.DrugCode, item.Name, Array.AsReadOnly(item.Ingredients ?? []), item.Strength,
                item.CatalogRevision, item.Ingredients is not null && current is not null && item.Matches(current));
            loaded.Add(new(drug, item.Dosage, item.Quantity.ToString(CultureInfo.InvariantCulture)));
        }
        ct.ThrowIfCancellationRequested();
        Visit = visit;
        Patient = patient;
        DoctorName = user.DisplayName;
        Version = rx?.Version ?? 0;
        Loaded = true;
        Dirty = NeedsReload = confirmedPendingRefresh = false;
        rows.Clear();
        rows.AddRange(loaded);
        errors.Clear();
        PublishCatalog(page);
        Status = Completed ? (rx is null ? "Phiếu đã hoàn tất · Không có đơn." : "Phiếu đã hoàn tất · Chỉ xem.")
            : rx is null ? "Chưa có đơn thuốc." : $"Đã tải đơn phiên bản {Version}.";
    }

    private async Task<PageResult<Drug>> PageAsync(string q, string? after, CancellationToken ct)
    {
        var page = await api.SearchDrugsAsync(q, after, ct);
        if (page.Items is null || page.Items.Any(d => d is null || string.IsNullOrWhiteSpace(d.Code) ||
            string.IsNullOrWhiteSpace(d.Name) || d.Revision <= 0)) throw new JsonException();
        return page with { Items = page.Items.Select(d => d with
            { Ingredients = Array.AsReadOnly(d.Ingredients?.ToArray() ?? []) }).ToArray() };
    }

    private async Task<Drug?> FindDrugAsync(string code, CancellationToken ct)
    {
        string? cursor = null;
        var seen = new HashSet<string>();
        do
        {
            var page = await PageAsync(code, cursor, ct);
            var exact = page.Items.FirstOrDefault(d => d.Code == code);
            if (exact is not null) return exact;
            cursor = page.Cursor;
        } while (cursor is not null && seen.Add(cursor));
        return null;
    }

    private void PublishCatalog(PageResult<Drug> page)
    {
        Catalog = Array.AsReadOnly(page.Items);
        Next = page.Cursor;
        for (var i = 0; i < rows.Count; i++)
        {
            var drug = rows[i].Drug;
            var latest = Catalog.FirstOrDefault(d => d.Code == drug.Code);
            if (latest is not null && !SameProduct(drug, latest))
                rows[i] = rows[i] with { Drug = drug with { IngredientsVerified = false } };
            if (!rows[i].Drug.Verified) errors[(i, "drug_code")] = MissingDetails;
        }
    }

    private static bool SameProduct(Drug drug, Drug? current) =>
        current is { Verified: true } && current.Revision == drug.Revision && current.Name == drug.Name &&
        current.Strength == drug.Strength && current.Ingredients.SequenceEqual(drug.Ingredients);

    // PATCH accepts a code, not an expected catalog revision. Recheck before an ordinary
    // submission; an explicit confirmation already has K8's stronger transaction-bound HMAC.
    private async Task<bool> CheckCatalogAsync(CancellationToken ct)
    {
        for (var i = 0; i < rows.Count; i++)
        {
            var drug = rows[i].Drug;
            var current = await FindDrugAsync(drug.Code, ct);
            if (SameProduct(drug, current)) continue;
            drug = drug with { IngredientsVerified = false };
            rows[i] = rows[i] with { Drug = drug };
            errors[(i, "drug_code")] = current is null ? "Không tìm thấy mã thuốc trong danh mục." : MissingDetails;
            if (current is { Verified: false }) Warning = RxWarning.Missing(i + 1, drug);
            Status = $"Chưa lưu · Danh mục đã thay đổi ở dòng {i + 1}. Hãy tìm và chọn lại thuốc.";
            return false;
        }
        return true;
    }

    public Task SearchAsync(string query, string? after, CancellationToken ct) =>
        !CanEdit ? Task.CompletedTask : RunAsync("Đang tìm thuốc…", async () =>
        {
            var page = await PageAsync(query, after, ct);
            ct.ThrowIfCancellationRequested();
            PublishCatalog(page);
            Status = (Dirty ? "Chưa lưu · " : "") + (Catalog.Count == 0 ? "Không tìm thấy thuốc."
                : $"Có {Catalog.Count} thuốc trên trang này.");
        });

    private const string MissingDetails = "Thiếu, chưa xác minh hoặc đã đổi hoạt chất. Hãy chọn lại thuốc từ danh mục.";

    public static bool ValidReason(string value) => ValidText(value);

    // Reject strings made solely of invisible characters; K8 remains authoritative.
    private static bool ValidText(string value)
    {
        if (value.Contains('\0') || value.EnumerateRunes().Count() > 500) return false;
        try { value = value.Normalize(NormalizationForm.FormKD); }
        catch (ArgumentException) { return false; }
        return value.EnumerateRunes().Any(r => !Rune.IsWhiteSpace(r) &&
            Rune.GetUnicodeCategory(r) is not (UnicodeCategory.Control or UnicodeCategory.Format or
            UnicodeCategory.NonSpacingMark or UnicodeCategory.SpacingCombiningMark or UnicodeCategory.EnclosingMark) &&
            r.Value is not (0x115f or 0x1160 or 0x2065 or 0x2800 or >= 0xfff0 and <= 0xfff8 or >= 0xe0000 and <= 0xe0fff));
    }

    private RxRequest[]? Validate()
    {
        errors.Clear();
        var sent = new RxRequest[rows.Count];
        var seen = new HashSet<string>();
        for (var i = 0; i < rows.Count; i++)
        {
            var line = rows[i];
            if (!line.Drug.Verified)
            {
                errors[(i, "drug_code")] = MissingDetails;
                Warning ??= RxWarning.Missing(i + 1, line.Drug);
            }
            else if (!seen.Add(line.Drug.Code)) errors[(i, "drug_code")] = "Thuốc đã có trong đơn.";
            if (!ValidText(line.Dosage)) errors[(i, "dosage")] = "Nhập liều dùng từ 1 đến 500 ký tự.";
            if (!int.TryParse(line.Quantity, NumberStyles.None, CultureInfo.InvariantCulture, out var quantity) ||
                quantity is < 1 or > 99) errors[(i, "quantity")] = "Nhập số nguyên từ 1 đến 99.";
            sent[i] = new(line.Drug.Code, line.Dosage, quantity);
        }
        if (rows.Count > 0 && errors.Count == 0) return sent;
        Status = rows.Count == 0 ? "Chưa lưu · Cần ít nhất một thuốc." : "Chưa lưu · Kiểm tra các dòng được đánh dấu.";
        return null;
    }

    public Task SaveAsync(CancellationToken ct) => !CanSave ? Task.CompletedTask : SendAsync(null, null, null, ct);

    // The displayed instance is a single-use capability. Even edit + undo, a failed read, dismissal,
    // or a subsequent identical-looking prompt makes an earlier dialog callback ineligible.
    public Task ConfirmAsync(RxWarning prompt, string? reason, CancellationToken ct)
    {
        if (!CanEdit || !Dirty || !ReferenceEquals(prompt, Warning) || pendingToken is null ||
            !prompt.CanConfirm || (prompt.NeedsReason && !ValidReason(reason ?? ""))) return Task.CompletedTask;
        return prompt.NeedsReason ? SendAsync(pendingToken, null, reason, ct)
                                  : SendAsync(null, pendingToken, null, ct);
    }

    private Task SendAsync(string? confirmation, string? review, string? reason, CancellationToken ct) =>
        RunAsync("Đang lưu đơn…", async () =>
        {
            var items = Validate();
            if (items is null) return;
            if (api.User.Id != Visit.DoctorId || !api.User.Roles.Contains("doctor"))
                throw new ClinicProblem(403, new ApiProblem { Code = "khong_phai_chu_luot" });
            if (confirmation is null && review is null && !await CheckCatalogAsync(ct)) return;
            ct.ThrowIfCancellationRequested();
            RxRead result;
            try { result = await api.WritePrescriptionAsync(visitId, Version, items, confirmation, review, reason, ct); }
            catch (ClinicProblem e)
            {
                if (e.Problem is null || !HandleWriteProblem(e)) throw;
                return;
            }
            if (result.VisitId != visitId || result.Version != Version + 1 || result.Items?.Length != items.Length ||
                result.Items.Where((s, i) => s is null || s.DrugCode != items[i].DrugCode ||
                    s.Dosage != items[i].Dosage || s.Quantity != items[i].Quantity).Any()) throw new JsonException();
            // The catalog can still change between preflight and PATCH on a normal save.
            // If so, the order really was written: name the changed lines, never resubmit.
            var changed = Enumerable.Range(0, items.Length).Where(i => result.Items[i].Ingredients is null ||
                !result.Items[i].Matches(rows[i].Drug)).Select(i => i + 1).ToArray();
            catalogNotice = changed.Length == 0 ? "" :
                $" Cần kiểm tra ngay: danh mục thay đổi khi lưu ở dòng {string.Join(", ", changed)}.";
            Version = result.Version;
            Dirty = false;
            NeedsReload = confirmedPendingRefresh = true;
            Status = "Máy chủ đã lưu · Đang tải lại…";
            Changed?.Invoke();
            var written = Version;
            await ReadAsync(ct);
            if (Version == written) Status = $"Đã lưu đơn phiên bản {Version}." + (Completed ? " Chỉ xem." : "");
            Status += catalogNotice;
        });

    private bool HandleWriteProblem(ClinicProblem e)
    {
        var problem = e.Problem!;
        var index = (problem.Line ?? 0) - 1;
        var field = problem.Field;
        if (InRange(index) && field is "drug_code" or "dosage" or "quantity")
        {
            errors[(index, field)] = problem.Code switch
            {
                "RX_DRUG_NOT_FOUND" => "Mã thuốc không có trong danh mục.",
                "RX_DUPLICATE_DRUG" => "Thuốc đã có trong đơn.",
                "RX_INGREDIENTS_MISSING" => MissingDetails,
                _ when field == "dosage" => "Liều dùng không hợp lệ (1–500 ký tự).",
                _ when field == "quantity" => "Số lượng không hợp lệ (số nguyên từ 1 đến 99).",
                _ => "Kiểm tra mã thuốc."
            };
            if (problem.Code == "RX_INGREDIENTS_MISSING")
            {
                var drug = rows[index].Drug with { IngredientsVerified = false };
                rows[index] = rows[index] with { Drug = drug };
                Warning = RxWarning.Missing(index + 1, drug);
            }
            Status = $"Chưa lưu · Kiểm tra dòng {index + 1}.";
            return true;
        }
        if (e.Status != 409) return false;
        switch (problem.Code)
        {
            case "RX_CONFIRMATION_STALE":
            case "STALE_VERSION":
                NeedsReload = true;
                Warning = RxWarning.Stale(problem.Code == "STALE_VERSION");
                break;
            case "RX_ALLERGY_MATCH":
            case "RX_ALLERGY_UNKNOWN":
            case "RX_ALLERGY_REVIEW_REQUIRED":
                var review = problem.Code == "RX_ALLERGY_REVIEW_REQUIRED";
                var token = review ? problem.ReviewConfirmationToken : problem.ConfirmationToken;
                if (token is not { Length: 64 } || !token.All(Uri.IsHexDigit) ||
                    (review ? problem.ConfirmationToken : problem.ReviewConfirmationToken) is not null ||
                    RxWarning.AllergyGate(problem, Lines) is not { } gate)
                {
                    NeedsReload = true;
                    Status = "Chưa lưu · Dữ liệu cảnh báo thiếu hoặc khác đơn đang xem. Hãy tải lại để đối chiếu.";
                    return true;
                }
                Warning = gate;
                pendingToken = token;
                Patient = Patient with { Allergy = problem.Allergy };
                break;
            default: return false;
        }
        Status = $"Chưa lưu · {Warning.Title}." + (NeedsReload ? " Hãy tải lại." : "");
        return true;
    }

    private async Task RunAsync(string message, Func<Task> operation)
    {
        if (Busy) return;
        ClearPrompt();
        Busy = true;
        Status = message;
        Changed?.Invoke();
        try { await operation(); }
        catch (ClinicProblem e)
        {
            if (e.Status is 401 or 403 or 404 or 409) NeedsReload = true;
            Status = (Dirty ? "Chưa lưu · " : "") + (e.Problem?.Code switch
            {
                "RX_EXAM_REQUIRED" => "Cần lưu nháp phiếu khám trước khi kê đơn.",
                "EXAM_LOCKED" => "Lượt đã khóa. Tải lại để kiểm tra trạng thái.",
                "RX_OVERRIDE_REASON" => "Cần nhập lý do lưu vượt hợp lệ. Bấm lưu để kiểm tra lại.",
                _ when e.Problem?.Field == "override_reason" => "Lý do lưu vượt phải có từ 1 đến 500 ký tự.",
                _ when e.Status == 413 => "Đơn vượt giới hạn 8 KiB của máy chủ.",
                _ => e.UserMessage
            });
        }
        catch (Exception e) when (e is HttpRequestException or OperationCanceledException or JsonException
            or IOException or FormatException or ObjectDisposedException)
        {
            Status = (Dirty ? "Chưa xác nhận lưu · Nội dung còn trong bộ nhớ. " : "") +
                (e is JsonException or FormatException ? "Dữ liệu trả về không hợp lệ." : "Mất kết nối hoặc quá thời gian chờ.");
        }
        finally
        {
            if (confirmedPendingRefresh)
                Status = "Máy chủ đã xác nhận lưu; chưa tải lại được đơn. Hãy tải lại. " + Status + catalogNotice;
            Busy = false;
            Changed?.Invoke();
        }
    }
}
