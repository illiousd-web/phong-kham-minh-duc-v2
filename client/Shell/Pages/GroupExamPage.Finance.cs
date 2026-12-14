using System.Net.Http;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed partial class GroupExamPage
{
    private async Task Settlement(GroupContract contract)
    {
        void Reset()
        {
            Edit($"Quyết toán hợp đồng {contract.Number} · {contract.CompanyName}");
            right.Children.Add(Link("Tải lại quyết toán", () => Settlement(contract)));
        }

        void Show(GroupSettlement data)
        {
            var confirmed = data.Status == "confirmed";
            right.Children.Add(Text(confirmed
                ? $"Đã xác nhận · Tài khoản #{data.ConfirmedBy} · {data.ConfirmedAt} (giờ Việt Nam)"
                : "Bản nháp · Chưa xác nhận"));
            right.Children.Add(Text(data.Snapshot.Counts()));
            right.Children.Add(Text(data.Snapshot.Amounts()));
            if (confirmed)
                right.Children.Add(Text("Đây là số liệu tại thời điểm xác nhận. Xem các khoản thu, hoàn hoặc hủy sau đó trong sổ hiện hành.", true));
            else if (desk.CanConfirmSettlement(data))
                right.Children.Add(Link("Xác nhận quyết toán", () => Confirm(data), sensitive: true));
            else
                right.Children.Add(Text("Chỉ quản lý được xác nhận sau khi hợp đồng đã đóng.", true));
            right.Children.Add(Link("Đối soát sổ hiện hành", () =>
                Balance(new(ContractId: contract.Id), $"{contract.CompanyName} · {contract.Number}")));
        }

        async Task Confirm(GroupSettlement draft)
        {
            GroupSettlement? saved;
            try { saved = await desk.ConfirmSettlementAsync(draft, scope); }
            catch (Exception e) when (e is HttpRequestException or OperationCanceledException or
                System.Text.Json.JsonException or ClinicProblem { Status: >= 500 })
            {
                Reset();
                Notify("Chưa rõ kết quả xác nhận. Tải lại quyết toán để kiểm tra, không gửi lại.", InfoBarSeverity.Warning);
                return;
            }
            catch (ClinicProblem)
            {
                Reset(); // Do not leave a stale confirmation button on screen.
                throw;
            }
            if (saved is null || scope.IsCancellationRequested) return;
            Reset();
            Show(saved);
        }

        Reset();
        var result = await desk.SettlementAsync(contract, scope);
        if (!scope.IsCancellationRequested) Show(result);
    }

    private async Task Balance(GroupScope path, string label, GroupBatch? batch = null, long? after = null)
    {
        Edit(label);
        var balance = await desk.BalanceAsync(path, after, scope);
        if (scope.IsCancellationRequested) return;
        right.Children.Add(Text($"Đã tiếp nhận: {balance.AdmittedCount} · Phải thu: {balance.Due}"));
        right.Children.Add(Text($"Tổng thu: {balance.Collected} · Hoàn: {balance.Refunded} · Hủy: {balance.Cancelled}"));
        right.Children.Add(Text($"Đã thu ròng: {balance.Paid} · Còn phải thu: {balance.Remaining}"));
        right.Children.Add(Link("Cập nhật số dư và phiếu mới nhất", () => Balance(path, label, batch)));
        if (batch is not null && balance.Remaining.Dong > 0)
            right.Children.Add(Link("Thu một phần hoặc toàn bộ", () => Payment(batch, balance, null, "pay")));
        if (balance.Items.Length == 0) right.Children.Add(Text("Chưa có giao dịch.", true));
        foreach (var posting in balance.Items)
        {
            var title = $"{GroupRules.Status(posting.Kind)} #{posting.Id} · {posting.Amount} · Đợt #{posting.BatchId}";
            right.Children.Add(Text($"{title}\n{posting.ActorName} · {AppointmentRules.WhenText(posting.CreatedAt)}" +
                (posting.Method is null ? "" : $" · {BillingRules.Method(posting.Method)}") +
                (posting.TransactionCode is null ? "" : $"\nMã giao dịch: {posting.TransactionCode}") +
                (posting.OriginalId is null ? "" : $"\nPhiếu gốc #{posting.OriginalId}") +
                (posting.Note is null ? "" : $"\n{posting.Note}")));
            right.Children.Add(Link($"Chọn phiếu #{posting.Id} để in (F4)", () =>
            {
                documents([new PrintChoice(PrintKind.KskReceipt, posting.Id, title)]);
                Notify($"Đã chọn {title}. Nhấn F4 để xem trước.", InfoBarSeverity.Informational);
                return Task.CompletedTask;
            }));
            if (batch is null || !desk.Adjust || posting.Kind != "pay" || posting.Refundable.Dong == 0) continue;
            right.Children.Add(Link($"Hoàn tiền · Tối đa {posting.Refundable}", () => Payment(batch, balance, posting, "refund")));
            if (posting.Refundable == posting.Amount)
                right.Children.Add(Link($"Hủy phiếu thu #{posting.Id}", () => Payment(batch, balance, posting, "cancel")));
        }
        if (balance.Next is long cursor)
            right.Children.Add(Link("Giao dịch cũ hơn", () => Balance(path, label, batch, cursor)));
    }

    private Task Payment(GroupBatch batch, GroupBalance balance, GroupPosting? original, string kind)
    {
        // Keep only this server balance alive; no editable client-side debt or subtotal.
        documents([]);
        right.Children.Clear();
        fields.Clear();
        detail.ChangeView(null, 0, null, true);
        Task Reload() => Balance(new(BatchId: batch.Id), BatchLabel(batch), batch);
        right.Children.Add(Text(BatchLabel(batch)));
        var limit = original?.Refundable ?? balance.Remaining;
        right.Children.Add(Text(original is null ? $"Còn phải thu {limit} · Cho phép thu nhiều lần."
            : $"Phiếu #{original.Id} · {original.Amount} · Còn có thể hoàn {limit}"));
        var amount = Field("amount", "Số tiền (đồng) *", limit.Dong.ToString());
        amount.IsReadOnly = kind == "cancel";
        var method = new ComboBox { Header = "Phương thức *", HorizontalAlignment = HorizontalAlignment.Stretch };
        method.Items.Add("Tiền mặt");
        method.Items.Add("Chuyển khoản");
        method.SelectedIndex = 0;
        if (kind != "cancel") right.Children.Add(method);
        var code = Field("transaction_code", "Mã giao dịch chuyển khoản *");
        code.Visibility = Visibility.Collapsed;
        method.SelectionChanged += (_, _) =>
        {
            code.Text = "";
            code.Visibility = method.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
        };
        var note = original is null ? Field("note", "Ghi chú") : Field("reason", "Lý do bắt buộc *");
        Submit(GroupRules.Status(kind), () => desk.PostAsync(batch, balance, original, kind, amount.Text,
            method.SelectedIndex == 1 ? "transfer" : "cash", code.Text, note.Text, scope), Reload);
        right.Children.Add(Link("Quay lại đối soát", Reload));
        return Task.CompletedTask;
    }
}
