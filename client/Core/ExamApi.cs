using System.Text.Json;

namespace MinhDuc.Core;

public sealed record IcdItem(string Code, string Name);
internal sealed record ExamHeader(string Code, string FullName, string? BirthDate, string ServiceDate,
                                  AdministrativeProfile? Administrative = null, string? Phone = null);
internal sealed record ExamData(ExamHeader Patient, Dictionary<string, JsonElement> Content,
                                IcdItem[] Diagnoses, decimal? Bmi);
internal sealed record ExamRead(string State, long Version, long Revision, ExamData Data,
                                long? DoctorId, DateTimeOffset? RecordedAt, string? Reason);
internal sealed record DraftResult(long Version, decimal? Bmi);
internal sealed record RevisionResult(long Revision, Visit? Visit);

public sealed partial class ClinicApi
{
    public Task<PageResult<IcdItem>> SearchIcdAsync(string query, string? after, CancellationToken ct) =>
        session.CallAsync<PageResult<IcdItem>>(HttpMethod.Get, "icd?q=" + Uri.EscapeDataString(query)
            + (after is null ? "" : "&after=" + Uri.EscapeDataString(after)), null, null, ct);

    internal Task<ExamRead> ReadExamAsync(long visitId, CancellationToken ct) =>
        session.CallAsync<ExamRead>(HttpMethod.Get, "exams?visit_id=" + Number(visitId), null, null, ct);

    internal Task<DraftResult> SaveDraftAsync(long visitId, long version,
        Dictionary<string, object> content, CancellationToken ct) =>
        session.CallAsync<DraftResult>(HttpMethod.Patch, "exams", new { visit_id = visitId, version, content }, null, ct);

    internal Task<RevisionResult> SubmitExamAsync(bool correction, object body, string key, CancellationToken ct) =>
        session.CallAsync<RevisionResult>(HttpMethod.Post, correction ? "exams/corrections" : "exams/finish", body, key, ct);
}
