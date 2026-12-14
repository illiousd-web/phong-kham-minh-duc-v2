using System.Globalization;
using System.Text.Json;
using System.Text.Json.Serialization;

namespace MinhDuc.Core;

public sealed record GroupSettlementSnapshot(long CompanyId, string ContractNumber,
    [property: JsonRequired] long PlannedCount, [property: JsonRequired] long AdmittedCount,
    [property: JsonRequired] long ExaminedCount, [property: JsonRequired] Money UnitPrice,
    [property: JsonRequired] Money Due, [property: JsonRequired] Money Collected,
    [property: JsonRequired] Money Refunded, [property: JsonRequired] Money Cancelled,
    [property: JsonRequired] Money Paid, [property: JsonRequired] Money Remaining)
{
    public string Counts() => $"Dự kiến (danh sách): {PlannedCount} · Đã tiếp nhận: {AdmittedCount} · " +
        $"Thực khám (lượt đã hoàn tất): {ExaminedCount}";

    public string Amounts() => $"Phải thu theo số đã tiếp nhận: {AdmittedCount} × {UnitPrice} = {Due}\n" +
        $"Tổng thu: {Collected} · Hoàn: {Refunded} · Hủy thu: {Cancelled}\n" +
        $"Đã thu ròng: {Paid} · Còn phải thu: {Remaining}";

    // Check the server projection, never substitute local figures or a live package price.
    internal bool Consistent(GroupContract contract) =>
        CompanyId == contract.CompanyId && ContractNumber == contract.Number &&
        ExaminedCount >= 0 && ExaminedCount <= AdmittedCount && AdmittedCount <= PlannedCount &&
        UnitPrice.Dong > 0 && UnitPrice == contract.Amount &&
        Due.Dong == checked(AdmittedCount * UnitPrice.Dong) &&
        Due == Paid.Plus(Remaining) && Collected == Paid.Plus(Refunded).Plus(Cancelled);
}

public sealed record GroupSettlement(long ContractId, string Status, string SourceVersion,
    [property: JsonRequired] bool CanConfirm, GroupSettlementSnapshot Snapshot,
    string? ConfirmedAt, long? ConfirmedBy)
{
    internal bool ValidConfirmation() => Status == "confirmed" && !CanConfirm && ConfirmedBy > 0 &&
        DateTime.TryParseExact(ConfirmedAt, "dd/MM/yyyy HH:mm:ss", CultureInfo.InvariantCulture,
            DateTimeStyles.None, out _);
}

public sealed partial class GroupExamDesk
{
    private GroupSettlement? settlement;

    public async Task<GroupSettlement> SettlementAsync(GroupContract contract, CancellationToken ct)
    {
        settlement = null;
        Require(Finance && contract.Id > 0 && contract.CompanyId > 0);
        var data = await api.GroupQueryAsync<GroupSettlement>(
            new { action = "settlement", contract_id = contract.Id }, ct);
        ct.ThrowIfCancellationRequested();
        if (data.ContractId != contract.Id || data.Snapshot is null || !data.Snapshot.Consistent(contract) ||
            data.SourceVersion is not { Length: 64 } || !data.SourceVersion.All(char.IsAsciiHexDigitLower) ||
            !(data is { Status: "draft", ConfirmedAt: null, ConfirmedBy: null } || data.ValidConfirmation()))
            throw new GroupError("Số liệu quyết toán chưa khớp. Tải lại hợp đồng và đối soát trước khi xác nhận.");
        if (contract.Status == "closed" && Adjust && data is { Status: "draft", CanConfirm: true })
            settlement = data;
        return data;
    }

    public bool CanConfirmSettlement(GroupSettlement data) =>
        settlement is not null && Adjust && ReferenceEquals(data, settlement);

    public async Task<GroupSettlement?> ConfirmSettlementAsync(GroupSettlement data, CancellationToken ct)
    {
        if (!CanConfirmSettlement(data))
            throw new GroupError("Chỉ quản lý được xác nhận bản nháp mới nhất của hợp đồng đã đóng. Hãy tải lại.");
        var s = data.Snapshot;
        var saved = await SendAsync<GroupSettlement>("Xác nhận quyết toán hợp đồng?",
            $"Hợp đồng {s.ContractNumber} · Doanh nghiệp #{s.CompanyId}\n{s.Counts()}\n{s.Amounts()}\n" +
            "Bản đã xác nhận không thay đổi khi có giao dịch mới. Thao tác này không thu tiền.",
            "Xác nhận quyết toán", new { action = "confirm_settlement", data.ContractId, data.SourceVersion }, ct);
        if (saved is not null && (!saved.ValidConfirmation() || saved.ContractId != data.ContractId ||
            saved.SourceVersion != data.SourceVersion || saved.Snapshot != data.Snapshot))
            throw new JsonException();
        return saved;
    }
}
