using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// One workspace for the selected server day. The range view uses a different,
// manager-only route and has no mutation controls.
internal sealed class SettlementPage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly bool reports;
    private readonly Action<IReadOnlyList<PrintChoice>> showDocuments;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly TextBox from = DayBox(), to = DayBox();
    private readonly StackPanel summary = new() { Spacing = 10 }, detail = new() { Spacing = 9 };
    private readonly ScrollViewer left, right;
    private readonly Dictionary<string, (Control Input, TextBlock Error)> fields = [];
    private SettlementDesk desk;
    private TextBox? count;
    public bool IsWorking { get; private set; }

    internal SettlementPage(ClinicApi api, DialogGate dialogs, bool reports, CancellationToken workspace,
        Action<IReadOnlyList<PrintChoice>> showDocuments)
    {
        this.showDocuments = showDocuments;
        this.api = api;
        this.dialogs = dialogs;
        this.reports = reports;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new SettlementDesk(api, ConfirmAsync);
        var layout = new Grid { RowSpacing = 8 };
        foreach (var unit in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, unit) });
        var bar = Horizontal();
        from.Header = reports ? "Từ ngày" : "Ngày quyết toán";
        to.Header = "Đến ngày";
        bar.Children.Add(Field("day", from));
        if (reports) bar.Children.Add(Field("to", to));
        bar.Children.Add(ButtonFor("Tải lại", () => ReloadAsync()));
        bar.Children.Add(ButtonFor("Hôm nay", () => ReloadAsync(today: true)));
        bar.Children.Add(Text(reports ? "Chọn ngày đã chốt để in · F4" : "00:00 đến 24:00 · Giờ Việt Nam", "ClinicQuiet"));
        layout.Children.Add(bar);
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        Grid.SetRow(notice, 1);
        layout.Children.Add(notice);
        var columns = new Grid { ColumnSpacing = 12 };
        left = Pane(columns, summary, 2);
        right = Pane(columns, detail, 3);
        Grid.SetRow(columns, 2);
        layout.Children.Add(columns);
        Content = layout;
        from.TextChanging += (_, _) => InvalidateSelection();
        to.TextChanging += (_, _) => InvalidateSelection();
        Loaded += Load;
    }

    private static ScrollViewer Pane(Grid grid, StackPanel content, int size)
    {
        grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(size, GridUnitType.Star) });
        var scroll = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        var card = new Border { Child = scroll, Style = (Style)Application.Current.Resources["ExamCard"] };
        Grid.SetColumn(card, grid.Children.Count);
        grid.Children.Add(card);
        return scroll;
    }

    private async void Load(object sender, RoutedEventArgs args)
    {
        Loaded -= Load;
        await RunAsync(() => ReloadAsync(today: true));
    }

    private void InvalidateSelection()
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        ClearView();
        summary.Children.Add(Text("Chọn Tải lại để xem đúng ngày đã nhập.", "ClinicQuiet"));
    }

    private void ClearView()
    {
        count = null;
        showDocuments([]);
        foreach (var name in fields.Keys.Where(x => x != "day" && x != "to").ToArray()) fields.Remove(name);
        summary.Children.Clear();
        detail.Children.Clear();
        left.ChangeView(null, 0, null, true);
        right.ChangeView(null, 0, null, true);
    }

    private async Task ReloadAsync(bool today = false)
    {
        ClearView();
        desk = new SettlementDesk(api, ConfirmAsync);
        // The server, not the workstation clock, supplies the default date.
        SettlementDay? current = today ? await desk.DayAsync(null, scope) : null;
        if (current is not null) from.Text = to.Text = SettlementDesk.Date(current.Day);
        var first = SettlementDesk.ParseDate(from.Text, "day");
        if (!reports)
        {
            RenderDay(current ?? await desk.DayAsync(first, scope));
            return;
        }
        var data = await desk.ReportAsync(first, SettlementDesk.ParseDate(to.Text, "to"), scope);
        Title(summary, "Tổng hợp kỳ");
        summary.Children.Add(Text(data.Period, "ClinicQuiet"));
        foreach (var total in data.Totals()) summary.Children.Add(Text(total));
        summary.Children.Add(Text("Chờ thu tính tại cuối kỳ. Doanh thu không gồm chờ thu, Không thu hay phiếu hủy.", "ClinicQuiet"));
        Title(summary, "Chi tiết từng ngày");
        foreach (var day in data.Days)
        {
            var open = ButtonFor($"{SettlementDesk.Date(day.Day)} · {day.State}", () =>
            {
                RenderReportDay(day);
                return Task.CompletedTask;
            });
            open.HorizontalAlignment = HorizontalAlignment.Stretch;
            open.HorizontalContentAlignment = HorizontalAlignment.Left;
            summary.Children.Add(open);
        }
        RenderReportDay(data.Days[0]);
    }

    private void RenderReportDay(SettlementDay d)
    {
        showDocuments(desk.Printable(d));
        detail.Children.Clear();
        right.ChangeView(null, 0, null, true);
        foreach (var line in SettlementReport.Detail(d))
        {
            if (line.StartsWith("NGÀY ") || line.StartsWith("CHI TIẾT CHỨNG TỪ") ||
                line.StartsWith("ĐỐI CHIẾU CHUYỂN KHOẢN") || line.StartsWith("THUỐC THEO LÔ")) Title(detail, line);
            else detail.Children.Add(Text(line));
        }
    }

    private void RenderDay(SettlementDay d)
    {
        showDocuments(desk.Printable(d));
        Title(summary, SettlementDesk.Date(d.Day) + " · " + d.State);
        foreach (var line in d.Handover()) summary.Children.Add(Text(line));
        if (desk.CanAssign(d) &&
            d.EligibleReceptionists is { Length: > 0 } eligible)
        {
            var cashier = new ComboBox { Header = "Lễ tân phụ trách", PlaceholderText = "Chọn tài khoản",
                HorizontalAlignment = HorizontalAlignment.Stretch };
            foreach (var user in eligible) cashier.Items.Add($"{user.DisplayName} (#{user.Id})");
            summary.Children.Add(Field("receptionist_id", cashier));
            var prior = d.ResponsibleId ?? d.AssignedTo ?? d.HandoverBy;
            var reason = Input("reason", prior.HasValue ? "Lý do đổi người phụ trách" : "Lý do phân công", 500);
            summary.Children.Add(ActionButton(prior.HasValue ? "Đổi người phụ trách" : "Phân công lễ tân",
                () => desk.AssignAsync(d, cashier.SelectedIndex < 0 ? null : eligible[cashier.SelectedIndex],
                    reason.Text, scope), "Đã phân công lễ tân cho ngày này."));
        }
        if (desk.CanHandOver(d))
        {
            count = Input("counted_cash", "Tiền mặt đếm thực tế (đồng)");
            summary.Children.Add(ActionButton("Gửi bàn giao", () => desk.HandoverAsync(d, count.Text, scope), "Đã gửi bàn giao."));
        }
        if (desk.Manager && d.Status == "submitted")
        {
            if (!desk.CanDecide(d)) summary.Children.Add(Text("Cần quản lý khác xử lý bàn giao của bạn.", "ExamError"));
            else
            {
                if (d.Stale) summary.Children.Add(Text("Sổ đã đổi từ lúc bàn giao. Trả lại để lễ tân đếm và gửi lại.", "ExamError"));
                else if (d.Day >= d.ServerToday)
                    summary.Children.Add(Text("Chỉ chốt sau 00:00 ngày kế tiếp. Tải lại sau khi hết ngày.", "ClinicQuiet"));
                var reason = Input("reason", "Lý do trả lại hoặc giải trình lệch", 500);
                if (d.CashDifference != 0 || d.Unmatched > 0)
                    summary.Children.Add(Text("Còn lệch hoặc mã chưa khớp. Bắt buộc ghi lý do, không bù trừ.", "ExamError"));
                summary.Children.Add(ActionButton("Trả lại bàn giao", () => desk.DecideAsync(d, false, reason.Text, scope),
                    "Đã trả lại bàn giao."));
                if (!d.Stale && d.Day < d.ServerToday)
                    summary.Children.Add(ActionButton("Chốt và khóa ngày", () => desk.DecideAsync(d, true, reason.Text, scope),
                        "Đã chốt. Kỳ này đã khóa vĩnh viễn."));
            }
        }
        if (desk.Manager && d.Status == "closed") Corrections(d);
        Title(detail, $"Đối chiếu sao kê · {d.Unmatched} mã chưa khớp");
        if (d.Transfers.Length == 0) detail.Children.Add(Text("Không có chuyển khoản.", "ClinicQuiet"));
        foreach (var transfer in d.Transfers)
        {
            detail.Children.Add(Text(transfer.Describe(), transfer.Duplicate || transfer.Cancelled ? "ExamError" : "ClinicInk"));
            if (d.Status == "closed" || transfer.Duplicate) continue;
            var buttons = Horizontal();
            foreach (var matched in new[] { true, false })
            {
                if (transfer.ActorId is not null && matched == transfer.Matched) continue;
                var button = ActionButton(matched ? "Đã khớp" : "Chưa khớp",
                    () => desk.MatchAsync(d, transfer, matched, scope), "Đã ghi đối chiếu một mã.", keepCount: true);
                AutomationProperties.SetName(button, $"{button.Content} · {transfer.TransactionCode}");
                buttons.Children.Add(button);
            }
            detail.Children.Add(buttons);
        }
        Title(detail, $"Chờ thu · {d.PendingCount} khoản");
        foreach (var row in d.Rows.Where(r => r.Kind == "pending")) detail.Children.Add(Text(row.Describe()));
    }

    private void Corrections(SettlementDay d)
    {
        var receipts = d.Rows.Where(row => row.CanCorrect).ToArray();
        if (receipts.Length == 0) return;
        Title(summary, "Lịch sử điều chỉnh");
        var source = new ComboBox { Header = "Phiếu đã thu", PlaceholderText = "Chọn phiếu để xem lịch sử",
            HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var row in receipts) source.Items.Add($"{row.Label} · {SettlementReport.Dong(row.Amount)}");
        summary.Children.Add(source);
        var log = new StackPanel { Spacing = 5 };
        long cursor = 0;
        var next = new Button { Content = "Xem lịch sử" };
        next.Click += async (_, _) => await RunAsync(async () =>
        {
            if (source.SelectedIndex < 0) throw new SettlementError("Chọn phiếu đã thu để xem lịch sử.");
            var page = await desk.HistoryAsync(d, receipts[source.SelectedIndex], cursor, scope);
            scope.ThrowIfCancellationRequested();
            if (page.Entries.Length == 0) log.Children.Add(Text("Chưa có điều chỉnh.", "ClinicQuiet"));
            foreach (var entry in page.Entries)
            {
                log.Children.Add(Text(entry.Describe()));
                cursor = entry.Id;
            }
            NextPage(page.More);
        });
        void NextPage(bool more)
        {
            next.Content = cursor == 0 ? "Xem lịch sử" : "Xem tiếp";
            next.Visibility = more ? Visibility.Visible : Visibility.Collapsed;
        }
        source.SelectionChanged += (_, _) =>
        {
            cursor = 0;
            log.Children.Clear();
            NextPage(true);
        };
        summary.Children.Add(log);
        summary.Children.Add(next);

        var reversed = d.Rows.Where(r => r.Kind is "cancel" or "refund")
            .Select(r => (r.Source, r.RecordId)).ToHashSet();
        var eligible = d.Rows.Where(row => row.CanCorrect &&
            !reversed.Contains((row.Source, row.RecordId))).ToArray();
        if (eligible.Length == 0) return;
        Title(summary, "Điều chỉnh vào ngày hiện tại");
        var receipt = new ComboBox { Header = "Phiếu gốc", PlaceholderText = "Chọn phiếu thu",
            HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var row in eligible) receipt.Items.Add($"{row.Label} · {SettlementReport.Dong(row.Amount)}");
        summary.Children.Add(Field("record_id", receipt));
        summary.Children.Add(Text("Nhập số âm để giảm doanh thu, số dương chỉ để đảo khoản giảm đã ghi. Không hoàn tiền.", "ClinicQuiet"));
        var amount = Input("amount", "Điều chỉnh (đồng, có dấu)");
        var reason = Input("reason", "Lý do điều chỉnh", 500);
        summary.Children.Add(ActionButton("Duyệt điều chỉnh",
            () => desk.CorrectAsync(d, receipt.SelectedIndex < 0 ? null : eligible[receipt.SelectedIndex],
                amount.Text, reason.Text, scope), "Đã ghi điều chỉnh vào ngày hiện tại. Kỳ gốc không đổi.", today: true));
    }

    private Button ActionButton(string label, Func<Task<bool>> send, string success, bool keepCount = false, bool today = false)
    {
        var button = ButtonFor(label, async () =>
        {
            if (!await send()) return;
            var draft = keepCount ? count?.Text : null;
            try
            {
                await ReloadAsync(today);
                if (draft is not null && count is not null) count.Text = draft;
                Notify(success, InfoBarSeverity.Success);
            }
            catch (Exception)
            {
                ClearView();
                Notify(success + " Chưa tải lại được. Chọn Tải lại, không gửi lại.", InfoBarSeverity.Warning);
            }
        });
        PrescriptionWarningDialog.SuppressEnter(button);
        return button;
    }

    private Task<bool> ConfirmAsync(string title, string details, string action) =>
        AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, details, action, scope);

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = false;
        notice.IsOpen = false;
        foreach (var (input, message) in fields.Values)
        {
            message.Visibility = Visibility.Collapsed;
            AutomationProperties.SetIsDataValidForForm(input, true);
            AutomationProperties.SetHelpText(input, "");
        }
        try { await work(); }
        catch (Exception error)
        {
            if (scope.IsCancellationRequested) return;
            if (error is ClinicProblem { Status: 401 or 403 }) ClearView();
            var failure = error is ClinicProblem { Status: 403 } && desk.Reception && !desk.Manager
                ? new SettlementError("Chọn ngày bạn phụ trách hoặc nhờ quản lý kiểm tra phân công.", "day")
                : SettlementError.Explain(error);
            if (fields.TryGetValue(failure.Field, out var entry))
            {
                entry.Error.Text = failure.Message;
                entry.Error.Visibility = Visibility.Visible;
                AutomationProperties.SetHelpText(entry.Input, failure.Message);
                AutomationProperties.SetIsDataValidForForm(entry.Input, false);
                entry.Error.StartBringIntoView();
            }
            Notify(failure.Message + (desk.NeedsReload ? " Tải lại trước khi thao tác tiếp." : ""), InfoBarSeverity.Error);
        }
        finally { IsWorking = false; IsEnabled = true; }
    }

    private Button ButtonFor(string label, Func<Task> work)
    {
        var button = new Button { Content = label, VerticalAlignment = VerticalAlignment.Bottom };
        button.Click += async (_, _) => await RunAsync(work);
        return button;
    }

    private void Notify(string text, InfoBarSeverity severity)
    {
        notice.Message = text;
        notice.Severity = severity;
        notice.IsOpen = true;
    }

    private static StackPanel Horizontal() => new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    private static TextBlock Text(string text, string brush = "ClinicInk") => new()
    {
        Text = text, TextWrapping = TextWrapping.Wrap, VerticalAlignment = VerticalAlignment.Center,
        Foreground = (Brush)Application.Current.Resources[brush]
    };
    private static void Title(StackPanel panel, string text) =>
        panel.Children.Add(new TextBlock { Text = text, Style = (Style)Application.Current.Resources["ExamSectionTitle"] });
    private static TextBox DayBox() => new() { PlaceholderText = "dd/mm/yyyy", MaxLength = 10, Width = 138 };

    private StackPanel Field(string key, Control input)
    {
        var block = new StackPanel { Spacing = 3 };
        var error = Text("", "ExamError");
        error.Visibility = Visibility.Collapsed;
        fields.Add(key, (input, error));
        block.Children.Add(input);
        block.Children.Add(error);
        if (input == from || input == to) block.Width = 138;
        return block;
    }

    private TextBox Input(string key, string title, int limit = 32)
    {
        var field = new TextBox { Header = title, MaxLength = limit, IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        summary.Children.Add(Field(key, field));
        return field;
    }

    public void Dispose()
    {
        Loaded -= Load;
        lifetime.Cancel();
        lifetime.Dispose();
        ClearView();
        fields.Clear();
    }
}
