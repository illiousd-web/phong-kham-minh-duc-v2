using System.Globalization;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed class ClsPage : UserControl, IDisposable
{
    private readonly Action<IReadOnlyList<PrintChoice>> showDocuments;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly ClsDesk desk;
    private readonly TextBox visit = new() { Header = "ID lượt khám", Width = 165, MaxLength = 19 };
    private readonly StackPanel orders = new() { Spacing = 8 }, detail = new() { Spacing = 10 };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly Dictionary<string, TextBlock> errors = [];
    private readonly Button next;
    private readonly ScrollViewer listScroll, detailScroll;
    private long? after;
    public bool IsWorking { get; private set; }

    public ClsPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace, long? visitId,
        Action<IReadOnlyList<PrintChoice>> showDocuments)
    {
        this.showDocuments = showDocuments;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new ClsDesk(api, (title, text, action) =>
            AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, text, action, scope));
        var layout = new Grid { RowSpacing = 8 };
        foreach (var unit in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            layout.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, unit) });
        var bar = new StackPanel { Spacing = 8, Orientation = Orientation.Horizontal };
        visit.Text = visitId?.ToString(CultureInfo.InvariantCulture) ?? "";
        visit.PlaceholderText = desk.CanListAll ? "Tất cả lượt" : "Lượt phụ trách";
        bar.Children.Add(visit);
        bar.Children.Add(ActionButton("Mở / tải lại", () => LoadAsync(null)));
        next = ActionButton("Trang tiếp", () => LoadAsync(desk.Next));
        next.IsEnabled = false;
        bar.Children.Add(next);
        layout.Children.Add(bar);
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        Grid.SetRow(notice, 1);
        layout.Children.Add(notice);
        var columns = new Grid { ColumnSpacing = 12 };
        listScroll = Pane(columns, orders);
        detailScroll = Pane(columns, detail);
        Grid.SetRow(columns, 2);
        layout.Children.Add(columns);
        Content = layout;
        visit.TextChanging += (_, _) =>
        {
            if (!IsWorking) { Clear(); notice.IsOpen = false; }
        };
        Loaded += FirstLoad;
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        if (desk.CanListAll || visit.Text.Length > 0) await RunAsync(() => LoadAsync(null));
        else orders.Children.Add(Text("Mở từ Phiếu khám hoặc nhập ID lượt bạn phụ trách để xem chỉ định."));
    }

    private void Clear()
    {
        showDocuments([]);
        errors.Clear();
        orders.Children.Clear();
        detail.Children.Clear();
        next.IsEnabled = false;
        listScroll.ChangeView(null, 0, null, true);
        detailScroll.ChangeView(null, 0, null, true);
    }

    private async Task LoadAsync(long? cursor)
    {
        Clear();
        long? id = null;
        if (!string.IsNullOrWhiteSpace(visit.Text))
        {
            if (!long.TryParse(visit.Text.Trim(), NumberStyles.None, CultureInfo.InvariantCulture, out var n) || n <= 0)
                throw new ClsError("Nhập ID lượt khám là số nguyên dương.", "visit_id");
            id = n;
        }
        await desk.LoadAsync(id, cursor, scope);
        if (scope.IsCancellationRequested) return;
        after = cursor;
        next.IsEnabled = desk.Next.HasValue;
        orders.Children.Add(Title("Chỉ định từ máy chủ"));
        if (desk.Orders.Count == 0) orders.Children.Add(Text("Chưa có chỉ định."));
        foreach (var item in desk.Orders)
        {
            var row = ActionButton("", () => { Select(item); return Task.CompletedTask; });
            row.HorizontalAlignment = HorizontalAlignment.Stretch;
            row.HorizontalContentAlignment = HorizontalAlignment.Left;
            row.Content = Text($"{item.Summary}\n{Status(item)} · Còn {item.Remaining}");
            orders.Children.Add(row);
        }
        if (desk.OrderingFor is not null) AddOrder();
        else
        {
            detail.Children.Add(Title(desk.Reception ? "Thu theo chỉ định" : "Chi tiết chỉ định"));
            detail.Children.Add(Text("Chọn một chỉ định đã lập để xem số tiền và trạng thái thực hiện."));
            if (desk.Doctor) detail.Children.Add(Text("Chỉ thêm hoặc xác nhận thực hiện cho lượt đang khám do bạn phụ trách."));
        }
    }

    private static string Status(ClsOrder order) =>
        (order.VisitStatus == "cancelled" ? "Lượt đã hủy · " : "") +
        (order.Performed ? "Đã thực hiện" : "Chưa thực hiện") + " · " + order.StatusLabel +
        (order.PendingAdjustment is { } pending ? $" · Chờ duyệt: {pending.Label}" : "");

    private void ResetDetail()
    {
        showDocuments([]);
        errors.Clear();
        detail.Children.Clear();
        detailScroll.ChangeView(null, 0, null, true);
    }

    private void AddOrder()
    {
        ResetDetail();
        detail.Children.Add(Title("Thêm chỉ định"));
        detail.Children.Add(Text(desk.OrderingFor!));
        if (desk.Available.Count == 0)
        {
            detail.Children.Add(Text("Chưa có chỉ số đang dùng có giá. Kiểm tra danh mục và bảng giá với quản lý."));
            return;
        }
        var items = new ComboBox { Header = "Chỉ số có giá", PlaceholderText = "Chọn mã và tên chỉ số",
            HorizontalAlignment = HorizontalAlignment.Stretch };
        foreach (var item in desk.Available)
            items.Items.Add(new ComboBoxItem { Content = $"{item.Code} · {item.Name} · {item.Price}" });
        Field("code", items);
        detail.Children.Add(Text("Không cần thu trước khi thực hiện. Giá được ghi tại thời điểm lập chỉ định."));
        detail.Children.Add(ActionButton("Lập chỉ định", () => SubmitAsync(() =>
            desk.OrderAsync(items.SelectedIndex < 0 ? null : desk.Available[items.SelectedIndex], scope)), true));
    }

    private void OrderHeading(ClsOrder order)
    {
        ResetDetail();
        detail.Children.Add(Title(Status(order)));
        detail.Children.Add(Text(order.Summary));
        detail.Children.Add(Text(order.Balance));
        showDocuments(desk.Printable(order));
    }

    private void Select(ClsOrder order)
    {
        OrderHeading(order);
        if (order.PendingAdjustment is { } pending)
        {
            detail.Children.Add(Text(pending.Details));
            if (desk.CanDecide(order, false))
            {
                var why = ReasonField("Lý do quyết định (bắt buộc nếu từ chối)");
                if (desk.CanDecide(order, true))
                    detail.Children.Add(ActionButton("Duyệt đề nghị", () =>
                        SubmitAsync(() => desk.DecideAsync(order, true, why.Text, scope)), true));
                else detail.Children.Add(Text("Trạng thái đã thay đổi. Không thể duyệt đề nghị cũ."));
                detail.Children.Add(ActionButton("Từ chối đề nghị", () =>
                    SubmitAsync(() => desk.DecideAsync(order, false, why.Text, scope)), true));
            }
        }
        if (desk.CanPerform(order))
            detail.Children.Add(ActionButton("Ghi nhận đã thực hiện", () =>
                SubmitAsync(() => desk.PerformAsync(order, scope)), true));

        if (desk.CanPay(order))
        {
            detail.Children.Add(Title($"Thu đủ một lần · {order.Remaining}"));
            if (order.PendingAdjustment is not null)
                detail.Children.Add(Text("Đề nghị chờ duyệt chưa làm thay đổi số phải thu. Kiểm tra trước khi nhận tiền."));
            var payment = Method(false);
            detail.Children.Add(ActionButton("Kiểm tra khoản thu", () =>
            {
                var (mode, code) = payment();
                return SubmitAsync(() => desk.PayAsync(order, mode, code, scope));
            }, true));
        }
        foreach (var kind in new[] { "cancel", "no_charge", "discount", "refund" })
        {
            if (!desk.CanRequest(order, kind)) continue;
            detail.Children.Add(ActionButton("Đề nghị: " + ClsAdjustment.KindLabel(kind),
                () => { Request(order, kind); return Task.CompletedTask; }));
        }
        detail.Children.Add(ActionButton("Lịch sử điều chỉnh", async () =>
        {
            var history = await desk.HistoryAsync(order, scope);
            if (scope.IsCancellationRequested) return;
            OrderHeading(order);
            Back(order);
            detail.Children.Add(Title("Lịch sử điều chỉnh · tối đa 100 đề nghị mới nhất"));
            if (history.Length == 0) detail.Children.Add(Text("Chưa có đề nghị."));
            foreach (var entry in history) detail.Children.Add(Text(entry.Details));
        }));
        if (desk.OrderingFor is not null)
            detail.Children.Add(ActionButton("Thêm chỉ định", () => { AddOrder(); return Task.CompletedTask; }));
    }

    private void Back(ClsOrder order) =>
        detail.Children.Add(ActionButton("Quay lại chỉ định", () => { Select(order); return Task.CompletedTask; }));

    private TextBox ReasonField(string title)
    {
        var why = new TextBox { Header = title, MaxLength = 500, TextWrapping = TextWrapping.Wrap };
        Field("reason", why);
        return why;
    }

    private Func<(string Method, string Code)> Method(bool refund)
    {
        var method = new ComboBox { Header = refund ? "Phương thức hoàn" : "Phương thức thu", MinWidth = 180 };
        method.Items.Add("Tiền mặt");
        method.Items.Add("Chuyển khoản");
        method.SelectedIndex = 0;
        var code = new TextBox
        {
            Header = refund ? "Mã giao dịch hoàn mới" : "Mã giao dịch chuyển khoản",
            MaxLength = 100, Visibility = Visibility.Collapsed
        };
        detail.Children.Add(method);
        Field("transaction_code", code);
        var codeError = errors["transaction_code"];
        method.SelectionChanged += (_, _) =>
        {
            code.Visibility = method.SelectedIndex == 1 ? Visibility.Visible : Visibility.Collapsed;
            code.Text = "";
            code.ClearUndoRedoHistory();
            codeError.Visibility = Visibility.Collapsed;
        };
        return () => (method.SelectedIndex == 1 ? "transfer" : "cash", code.Text);
    }

    private void Request(ClsOrder order, string kind)
    {
        OrderHeading(order);
        Back(order);
        detail.Children.Add(Title("Đề nghị: " + ClsAdjustment.KindLabel(kind)));
        detail.Children.Add(Text("Chỉ có hiệu lực sau khi quản lý duyệt. Không sửa giá gốc."));
        var why = ReasonField("Lý do (bắt buộc)");
        TextBox? amount = null;
        if (kind is "discount" or "refund")
        {
            amount = new TextBox { Header = kind == "refund" ? "Số tiền hoàn (đồng)" : "Số tiền giảm (đồng)", MaxLength = 25 };
            Field("amount", amount);
            detail.Children.Add(Text(kind == "refund" ? "Chỉ hoàn một lần, kể cả khi hoàn một phần." :
                "Số phải thu sau giảm phải lớn hơn 0. Muốn miễn toàn bộ, chọn Không thu."));
        }
        var method = kind == "refund" ? Method(true) : null;
        detail.Children.Add(ActionButton("Gửi quản lý duyệt", () =>
        {
            var (mode, code) = method?.Invoke() ?? ("", "");
            return SubmitAsync(() => desk.RequestAsync(order, kind, amount?.Text ?? "", why.Text, mode, code, scope));
        }, true));
    }

    private async Task SubmitAsync(Func<Task<string?>> submit)
    {
        var ack = await submit();
        if (ack is null || scope.IsCancellationRequested) return;
        try { await LoadAsync(after); }
        catch (Exception e) when (PageErrors.Expected(e) || e is ClsError)
        {
            Notify(ack + " Không tải lại được danh sách. Tải lại để đối chiếu, không gửi lại.", InfoBarSeverity.Warning);
            return;
        }
        Notify(ack, InfoBarSeverity.Success);
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = notice.IsOpen = false;
        foreach (var error in errors.Values) error.Visibility = Visibility.Collapsed;
        try { await work(); }
        catch (Exception e) when (PageErrors.Expected(e) || e is ClsError)
        {
            if (scope.IsCancellationRequested) return;
            var issue = ClsError.Explain(e);
            if (desk.NeedsReload)
            {
                Clear();
                if (e is ClinicProblem { Status: 409 })
                {
                    // Read only. Never replay the write with a fresh key after a stale balance.
                    try { await LoadAsync(after); }
                    catch (Exception retry) when (PageErrors.Expected(retry) || retry is ClsError) { Clear(); }
                }
            }
            if (errors.TryGetValue(issue.Field, out var label))
            {
                label.Text = issue.Message;
                label.Visibility = Visibility.Visible;
            }
            Notify(issue.Message, InfoBarSeverity.Error);
        }
        finally
        {
            IsWorking = false;
            if (!scope.IsCancellationRequested) IsEnabled = true;
        }
    }

    private void Notify(string message, InfoBarSeverity severity)
    {
        if (scope.IsCancellationRequested) return;
        notice.Severity = severity;
        notice.Message = message;
        notice.IsOpen = true;
    }

    private void Field(string field, Control control)
    {
        detail.Children.Add(control);
        var message = Text("");
        message.Foreground = (Brush)Application.Current.Resources["ExamError"];
        message.Visibility = Visibility.Collapsed;
        detail.Children.Add(message);
        errors[field] = message;
    }

    private Button ActionButton(string label, Func<Task> work, bool sensitive = false)
    {
        var button = new Button { Content = label, VerticalAlignment = VerticalAlignment.Bottom };
        if (sensitive) PrescriptionWarningDialog.SuppressEnter(button);
        button.Click += async (_, _) => await RunAsync(work);
        return button;
    }

    private static ScrollViewer Pane(Grid host, StackPanel content)
    {
        var scroll = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        var card = new Border { Child = scroll, Style = (Style)Application.Current.Resources["ExamCard"] };
        Grid.SetColumn(card, host.Children.Count);
        host.ColumnDefinitions.Add(new ColumnDefinition());
        host.Children.Add(card);
        return scroll;
    }

    private static TextBlock Text(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static TextBlock Title(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["ExamSectionTitle"] };

    public void Dispose()
    {
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
