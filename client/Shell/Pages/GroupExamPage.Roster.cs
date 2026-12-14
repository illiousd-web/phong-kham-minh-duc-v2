using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using WinRT.Interop;

namespace MinhDuc.Shell.Pages;

internal sealed partial class GroupExamPage
{
    private Task Batches(GroupContract? contract) => Browse<GroupBatch>(
        contract is null ? "Đợt khám" : $"Đợt khám · {contract.CompanyName} · {contract.Number}",
        new(ContractId: contract?.Id), b => BatchLabel(b), Batch, [], dates: true);

    private static string BatchLabel(GroupBatch batch) =>
        $"{batch.Name} · {GroupRules.Display(batch.ExamDate)}\n{batch.CompanyName} · HĐ {batch.ContractNumber}";

    private Task Batch(GroupBatch batch)
    {
        Edit(BatchLabel(batch));
        if (desk.Operations)
        {
            right.Children.Add(Text($"Giá đã chốt: {batch.Amount}/người."));
            right.Children.Add(Link("Thành viên · Tiếp nhận", () => Members(batch)));
            right.Children.Add(Text("Nhập CSV UTF-8 · tối đa 500 dòng dữ liệu, 256 KiB. Dòng đầu:", true));
            right.Children.Add(Text("member_code,patient_code,full_name,birth_date"));
            right.Children.Add(Text("Ngày sinh yyyy-MM-dd hoặc để trống. Hồ sơ đã có: điền mã bệnh nhân. " +
                "Nếu chưa có mã, đối chiếu hồ sơ K3 trước khi tiếp nhận.", true));
            right.Children.Add(Link("Chọn tệp CSV và xem trước", () => PickRoster(batch)));
        }
        if (desk.Finance)
            right.Children.Add(Link("Đối soát · Thu tiền · Biên nhận", () =>
                Balance(new(BatchId: batch.Id), BatchLabel(batch), batch)));
        return Task.CompletedTask;
    }

    private async Task PickRoster(GroupBatch batch)
    {
        var picker = new FileOpenPicker();
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(window));
        picker.FileTypeFilter.Add(".csv");
        var picked = await picker.PickSingleFileAsync();
        if (picked is null || scope.IsCancellationRequested) return;
        Edit(BatchLabel(batch));
        right.Children.Add(Link("Chọn tệp khác", () => PickRoster(batch)));
        using var stream = await picked.OpenReadAsync();
        var size = stream.Size;
        if (size is 0 or > GroupRules.MaxBytes)
            throw new GroupError("Tệp CSV phải có dữ liệu và không quá 256 KiB.");
        using var reader = new DataReader(stream);
        if (await reader.LoadAsync((uint)size) != size || stream.Size != size)
            throw new GroupError("Không đọc đủ tệp CSV. Kiểm tra lại tệp nguồn.");
        var bytes = new byte[(int)size];
        GroupPreview preview;
        try
        {
            reader.ReadBytes(bytes);
            preview = await desk.PreviewAsync(batch.Id, bytes, scope);
        }
        finally { Array.Clear(bytes); }
        if (scope.IsCancellationRequested) return;
        right.Children.Add(Text($"Xem trước · {preview.Total} dòng · {preview.Errors.Length} lỗi. Chưa ghi dữ liệu."));
        if (preview.Valid)
            Submit("Nhập toàn bộ danh sách", () => desk.ImportAsync(batch, preview, scope), () => Members(batch));
        else RosterErrors(preview.Errors);
        var rows = new ListView { MaxHeight = 340, SelectionMode = ListViewSelectionMode.None };
        foreach (var person in preview.Items)
            rows.Items.Add(Text($"{person.MemberCode} · {person.FullName} · {GroupRules.Display(person.BirthDate)}\n" +
                (string.IsNullOrEmpty(person.PatientCode) ? "Chưa có mã bệnh nhân" : $"BN {person.PatientCode}")));
        right.Children.Add(rows);
    }

    private void RosterErrors(GroupIssue[] errors)
    {
        right.Children.Add(Text("Không nhập một phần. Sửa tệp nguồn và xem trước lại."));
        foreach (var issue in errors)
            right.Children.Add(Text($"Dòng {issue.Row} · {issue.Column}: {issue.Message}"));
    }

    private Task Members(GroupBatch batch) => Browse<GroupMember>(BatchLabel(batch),
        new(BatchId: batch.Id), m => $"{m.MemberCode} · {m.FullName}\n{m.PatientCode} · " +
            $"{GroupRules.Display(m.BirthDate)} · {GroupRules.Status(m.Status)}",
        m => Member(batch, m), ["pending", "admitted"]);

    private async Task Member(GroupBatch batch, GroupMember member)
    {
        Edit(BatchLabel(batch));
        right.Children.Add(Text($"{member.MemberCode} · {member.FullName} · {GroupRules.Display(member.BirthDate)}\n" +
            $"{member.PatientCode ?? "Chưa gắn hồ sơ"} · {GroupRules.Status(member.Status)}"));
        if (member.Status == "pending" && member.VisitId is null)
        {
            if (member.PatientId is null)
            {
                right.Children.Add(Link("Đối chiếu lại hồ sơ K3", () => Member(batch, member)));
                var matches = await desk.CandidatesAsync(member, scope);
                if (scope.IsCancellationRequested) return;
                if (matches.Items.Length > 0 || matches.Truncated)
                {
                    right.Children.Add(Text("Có hồ sơ gần trùng. Kiểm tra mã, họ tên, ngày sinh và số điện thoại đã che. " +
                        "Chỉ chọn khi xác minh được đúng người. Nếu chưa rõ, quay lại, không gắn hồ sơ."));
                    if (matches.Truncated)
                        right.Children.Add(Text("Chỉ hiện tối đa 50 hồ sơ. Nếu không thấy người cần tìm, " +
                            "đề nghị bộ phận tiếp đón kiểm tra hồ sơ K3."));
                    foreach (var candidate in matches.Items)
                    {
                        right.Children.Add(Text(candidate.Label));
                        if (!candidate.Linkable)
                        {
                            right.Children.Add(Text("Không thể gắn: hồ sơ thiếu ngày sinh cần đối chiếu hoặc đã có thành viên khác trong đợt.", true));
                            continue;
                        }
                        Submit($"Chọn hồ sơ {candidate.PatientCode} để đối chiếu",
                            () => desk.LinkPatientAsync(member, candidate, scope), async () =>
                            {
                                await refresh();
                                if (!scope.IsCancellationRequested)
                                    await Member(batch, member with { PatientCode = candidate.PatientCode, PatientId = candidate.PatientId });
                            });
                    }
                    right.Children.Add(Link("Quay lại danh sách", () => refresh()));
                    return;
                }
                right.Children.Add(Text("Chưa thấy hồ sơ trùng. Tiếp nhận sẽ lập hồ sơ mới.", true));
            }
            Submit("Tiếp nhận vào đợt khám", () => desk.AdmitAsync(member, scope));
        }
        else if (member.VisitId is > 0)
            right.Children.Add(Link($"Mở hồ sơ đoàn · Lượt #{member.VisitId}", async () =>
            {
                var row = await desk.RecordAsync(member, scope);
                if (scope.IsCancellationRequested) return;
                Edit($"Thành viên #{row.Id} · Lượt khám #{row.VisitId}");
                right.Children.Add(Text(BatchLabel(batch)));
                right.Children.Add(Text($"{row.MemberCode} · BN {row.PatientCode}\n{row.FullName}\n" +
                    $"Ngày sinh: {GroupRules.Display(row.BirthDate)}\n{GroupRules.Status(row.Status)}"));
                // The K25 record response verifies the exact member/visit pair; never print from a patient search.
                documents([new PrintChoice(PrintKind.KskForm03, row.Id, $"Mẫu 03 · Thành viên #{row.Id} · Lượt #{row.VisitId}")]);
                right.Children.Add(Text(GroupRules.Form03Notice));
                right.Children.Add(Text("Nhấn F4 để xem trước Mẫu 03 khổ A4 cho người từ đủ 18 tuổi. " +
                    "Ô số căn cước và chữ ký để trống, ghi tay trên giấy.", true));
            }));
    }
}
