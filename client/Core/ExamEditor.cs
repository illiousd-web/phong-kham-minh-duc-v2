using System.Text.Json;

namespace MinhDuc.Core;

/// <summary>One editor per open visit. Owned by the UI thread, including async continuations.</summary>
public sealed class ExamEditor(ClinicApi api, long visitId, TimeProvider? clock = null)
{
    private sealed record Submission(bool Correction, object Body, string Key);
    private readonly TimeProvider time = clock ?? TimeProvider.System;
    private Dictionary<string, string> fields = new();
    private Dictionary<string, string> original = new();
    private readonly Dictionary<string, string> errors = new();
    private Submission? pending;
    private long generation;
    private long lastAttempt;
    private bool savingDraft;
    private bool accepted;
    private decimal? savedBmi;
    private IReadOnlyList<IcdItem> savedDiagnoses = [];

    public static readonly TimeSpan AutoSaveInterval = TimeSpan.FromSeconds(30);
    public event Action? Changed;
    public bool Loaded { get; private set; }
    public Visit Visit { get; private set; } = null!;
    public Patient Patient { get; private set; } = null!;
    private AdministrativeProfile? historicalProfile;

    public async Task<AdministrativeProfile?> AdministrativeAsync(CancellationToken ct)
    {
        if (!Loaded || NeedsReload || Visit.DoctorId != api.User.Id) throw new ClinicProblem(403, null);
        return Completed ? historicalProfile : await api.AdministrativeAsync(Patient.Id, ct);
    }

    public string DoctorName { get; private set; } = "";
    public DateTimeOffset? RegisteredAt => Visit?.RegisteredAt;
    public DateTimeOffset? RecordedAt { get; private set; }
    public IReadOnlyList<IcdItem> Diagnoses { get; private set; } = [];
    public string? CorrectionReason { get; private set; }
    public decimal? Bmi { get; private set; }
    public long Version { get; private set; }
    public long Revision { get; private set; }
    public bool Busy { get; private set; }
    public bool Dirty { get; private set; }
    public bool Conflict { get; private set; }
    public bool NeedsReload { get; private set; }
    public bool Completed { get; private set; }
    public bool Correcting { get; private set; }
    public bool PendingPost => pending is not null;
    public bool HasUnsaved => Dirty || PendingPost;
    public bool CanEdit => Loaded && (!Busy || savingDraft) && !NeedsReload && (!Completed || Correcting);
    public bool CanSave => CanEdit && !Busy && Dirty && !Completed;
    public bool CanFinish => CanEdit && !Busy && !Completed;
    public bool CanCorrect => Loaded && Completed && !Correcting && !Busy && !NeedsReload;
    public string Status { get; private set; } = "";
    public IReadOnlyDictionary<string, string> Errors => errors;
    public string Get(string key) => fields.GetValueOrDefault(key, "");

    public void Set(string key, string value)
    {
        if (!CanEdit || value == Get(key)) return;
        if (!Dirty) lastAttempt = time.GetTimestamp();
        fields[key] = value;
        generation++;
        Dirty = true;
        errors.Remove(key);
        if (key == "systolic") errors.Remove("diastolic");
        if (key is "height_cm" or "weight_kg") Bmi = null;
        if (key is "primary" or "secondary") Diagnoses = [];
        Status = Busy ? "Đang lưu · Có thay đổi mới chưa gửi." : "Chưa lưu · Thay đổi chỉ có trong bộ nhớ.";
        Changed?.Invoke();
    }

    // The shell confirms before replacing any local edits. Commit the entire read atomically:
    // a failed second request must never combine one patient's data with another version.
    public Task LoadAsync(CancellationToken ct) =>
        RunAsync("Đang tải phiếu…", () => ReadAsync(ct), allowEditing: false);

    private async Task ReadAsync(CancellationToken ct)
    {
        var visit = await api.VisitAsync(visitId, ct);
        var user = api.User;
        if (visit.Id != visitId || visit.PatientId <= 0 || visit.Version <= 0) throw new JsonException();
        if (visit.Status is not ("in_progress" or "completed"))
            throw new ClinicProblem(409, new ApiProblem { Code = "EXAM_LOCKED" });
        if (!user.Roles.Contains("doctor") || visit.DoctorId != user.Id)
            throw new ClinicProblem(403, new ApiProblem { Code = "khong_phai_chu_luot" });

        ExamRead? exam;
        try { exam = await api.ReadExamAsync(visitId, ct); }
        catch (ClinicProblem e) when (e.Status == 404 && e.Problem?.Code == "RECORD_NOT_FOUND" &&
                                      visit.Status == "in_progress" && !accepted && pending is null && Version == 0)
        {
            // Only a verified, started visit without a draft can create version zero.
            exam = null;
        }
        if (exam is not null && (exam.Data is not { Patient: not null, Diagnoses: not null, Content: not null }
            || exam.State is not ("draft" or "completed")
            || (exam.State == "draft" && (exam.Version <= 0 || visit.Status != "in_progress" || accepted))
            || (exam.State == "completed" && (exam.Revision <= 0 || exam.DoctorId != user.Id ||
                (accepted && exam.Revision < Revision))))) throw new JsonException();
        var patient = await api.PatientAsync(visit.PatientId, ct);
        if (patient.Id != visit.PatientId || patient.Allergy is null) throw new JsonException();
        _ = ClinicRules.AllergyLabel(patient.Allergy.State);
        var contents = exam is null ? new Dictionary<string, string>() : ExamFields.Read(exam.Data.Content);
        AdministrativeProfile? snapshot = null;
        if (exam is { State: "completed" })
        {
            // Only allergy is live. Snapshot demographics and ICD names are immutable.
            var header = exam.Data.Patient;
            snapshot = header.Administrative;
            if (snapshot is not null && snapshot.Id != patient.Id) throw new JsonException();
            if (string.IsNullOrWhiteSpace(header.Code) || header.Code != patient.Code) throw new JsonException();
            patient = patient with { FullName = header.FullName, Code = header.Code, BirthDate = header.BirthDate, Phone = header.Phone };
            visit = visit with { ServiceDate = header.ServiceDate, Status = "completed" };
        }
        ct.ThrowIfCancellationRequested();
        Visit = visit;
        historicalProfile = snapshot;
        Patient = patient;
        DoctorName = user.DisplayName;
        Version = exam?.Version ?? 0;
        Revision = exam?.Revision ?? 0;
        RecordedAt = exam?.RecordedAt;
        CorrectionReason = exam?.Reason;
        Completed = exam?.State == "completed";
        Diagnoses = savedDiagnoses = exam?.Data.Diagnoses ?? [];
        Bmi = savedBmi = exam?.Data.Bmi;
        fields = contents;
        original = new(contents);
        errors.Clear();
        Correcting = Dirty = Conflict = NeedsReload = accepted = false;
        pending = null;
        Loaded = true;
        Status = Completed ? $"Đã hoàn tất · Bản {Revision} · Chỉ xem."
            : Version == 0 ? "Phiếu mới · Chưa có nháp." : $"Đã tải nháp phiên bản {Version}.";
    }

    public Task TickAsync(CancellationToken ct) =>
        CanSave && time.GetElapsedTime(lastAttempt) >= AutoSaveInterval ? SaveAsync(ct) : Task.CompletedTask;

    public Task SaveAsync(CancellationToken ct)
    {
        if (!CanSave) return Task.CompletedTask;
        lastAttempt = time.GetTimestamp();
        return RunAsync("Đang lưu nháp…", async () =>
        {
            var content = Validate(requireIcd: false);
            if (content is not null) await SendDraftAsync(content, ct);
        }, allowEditing: true);
    }

    private async Task SendDraftAsync(Dictionary<string, object> content, CancellationToken ct)
    {
        var snapshot = generation;
        var result = await api.SaveDraftAsync(visitId, Version, content, ct);
        if (result.Version != Version + 1) throw new JsonException();
        Version = result.Version;
        var stamp = time.GetUtcNow().ToOffset(TimeSpan.FromHours(7));
        if (generation != snapshot)
        {
            Status = $"Đã lưu bản trước lúc {stamp:HH:mm:ss} · Có thay đổi mới chưa gửi.";
            return;
        }
        Bmi = result.Bmi;
        Dirty = false;
        Status = $"Đã lưu nháp lúc {stamp:HH:mm:ss}.";
    }

    public Task FinishAsync(CancellationToken ct)
    {
        if (!CanFinish) return Task.CompletedTask;
        return RunAsync("Đang hoàn tất…", async () =>
        {
            var content = Validate(requireIcd: true);
            if (content is null) return;
            // The K4 finish endpoint only accepts the version of an acknowledged draft.
            if (Dirty || Version == 0) await SendDraftAsync(content, ct);
            pending = new(false, new { visit_id = visitId, version = Version, visit_version = Visit.Version }, ClinicApi.NewKey());
            await SubmitAsync(ct);
        }, allowEditing: false);
    }

    public void BeginCorrection()
    {
        if (!CanCorrect) return;
        Correcting = true;
        Status = "Đang điều chỉnh · Không tự lưu.";
        Changed?.Invoke();
    }

    public void CancelCorrection()
    {
        if (!Correcting || Busy || NeedsReload) return;
        fields = new(original);
        Bmi = savedBmi;
        Diagnoses = savedDiagnoses;
        Correcting = Dirty = false;
        errors.Clear();
        Status = $"Bản {Revision} · Chỉ xem.";
        Changed?.Invoke();
    }

    public Task CorrectAsync(CancellationToken ct)
    {
        if (!Correcting || !CanEdit || Busy) return Task.CompletedTask;
        return RunAsync("Đang gửi điều chỉnh…", async () =>
        {
            var content = Validate(requireIcd: true);
            if (content is null) return;
            pending = new(true, new { visit_id = visitId, revision = Revision,
                reason = ClinicRules.Clean(Get("correction_reason")), content }, ClinicApi.NewKey());
            await SubmitAsync(ct);
        }, allowEditing: false);
    }

    private Dictionary<string, object>? Validate(bool requireIcd)
    {
        errors.Clear();
        var content = ExamFields.Snapshot(fields, requireIcd, errors);
        if (Correcting && !ClinicRules.ValidReason(Get("correction_reason")))
            errors["correction_reason"] = "Nhập lý do điều chỉnh từ 1 đến 500 ký tự.";
        if (errors.Count == 0) return content;
        Status = "Chưa gửi · Kiểm tra các trường được đánh dấu.";
        return null;
    }

    public Task RetryAsync(CancellationToken ct) =>
        PendingPost && !Conflict ? RunAsync("Đang gửi lại…", () => SubmitAsync(ct), allowEditing: false) : SaveAsync(ct);

    private async Task SubmitAsync(CancellationToken ct)
    {
        var post = pending!;
        RevisionResult result;
        try { result = await api.SubmitExamAsync(post.Correction, post.Body, post.Key, ct); }
        catch (ClinicProblem e) when (e.Status is >= 400 and < 500)
        {
            // Only a definitive POST rejection can retire a pending key on failure.
            // In particular an unsuccessful manual GET must not discard a retry.
            pending = null;
            NeedsReload = false;
            throw;
        }
        if (result.Revision != Revision + 1) throw new JsonException();
        // Confirmed writes remain locked even if the following GET fails.
        Revision = result.Revision;
        RecordedAt = null;
        CorrectionReason = null;
        Diagnoses = [];
        Bmi = null;
        NeedsReload = accepted = Completed = true;
        pending = null;
        Dirty = Correcting = false;
        Status = "Máy chủ đã xác nhận · Đang tải lại phiếu…";
        Changed?.Invoke();
        await ReadAsync(ct);
    }

    private async Task RunAsync(string message, Func<Task> operation, bool allowEditing)
    {
        if (Busy) return;
        Busy = true;
        savingDraft = allowEditing;
        Status = message;
        Changed?.Invoke();
        try { await operation(); }
        catch (ClinicProblem e)
        {
            if (e.Status is 401 or 403 or 409) NeedsReload = true;
            if (e.Status == 409) Conflict = true;
            var field = e.Problem?.Field;
            if (Correcting && (field == "reason" || e.Status == 422)) field = "correction_reason";
            if (field is not null) errors[field] = field switch
            {
                "primary" => "Kiểm tra mã ICD chính trong danh mục máy chủ.",
                "secondary" => "Kiểm tra các mã ICD phụ trong danh mục máy chủ.",
                "correction_reason" => "Lý do điều chỉnh không hợp lệ. Nhập từ 1 đến 500 ký tự.",
                _ => e.UserMessage
            };
            Status = e.Status switch
            {
                409 => "Phiếu đã thay đổi hoặc bị khóa. Đã dừng tự lưu. Xem, sao chép nội dung rồi tải lại.",
                413 => "Nội dung vượt giới hạn 8 KiB của máy chủ. Rút gọn rồi thử lại.",
                403 when e.Problem?.Code == "khong_phai_chu_luot" => "Bạn không phải bác sĩ phụ trách lượt này.",
                _ => e.UserMessage
            };
            if (pending is not null) NeedsReload = true;
            if (accepted) Status = "Đã ghi trên máy chủ; chưa tải lại được bản mới. " + Status;
        }
        catch (Exception e) when (e is HttpRequestException or OperationCanceledException or JsonException
            or IOException or FormatException or ObjectDisposedException)
        {
            if (pending is not null) NeedsReload = true;
            Status = accepted ? "Đã ghi trên máy chủ; chưa tải lại được phiếu. Hãy tải lại."
                : PendingPost ? "Chưa xác nhận được kết quả. Thử gửi lại cùng yêu cầu hoặc tải lại phiếu."
                : e is JsonException or FormatException ? "Phản hồi không đúng định dạng. Chưa xác nhận lưu."
                : "Mất kết nối hoặc quá thời gian chờ. Chưa xác nhận lưu; nội dung vẫn ở bộ nhớ.";
        }
        finally
        {
            Busy = savingDraft = false;
            Changed?.Invoke();
        }
    }
}
