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

    public ClsPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace, long? visitId)
    {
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

    private static string Status(ClsOrder order) => order.VisitStatus == "cancelled" ? "Lượt đã hủy" :
        (order.Performed ? "Đã thực hiện" : "Chưa thực hiện") + " · " +
        (order.Remaining.Dong == 0 ? "Đã thu đủ" : order.Paid.Dong > 0 ? "Đã thu một phần" : "Chưa thu");

    private void ResetDetail()
    {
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

    private void Select(ClsOrder order)
    {
        ResetDetail();
        detail.Children.Add(Title($"Chỉ định #{order.Id} · {Status(order)}"));
        detail.Children.Add(Text(order.Summary));
        detail.Children.Add(Text(order.Balance));
        if (desk.CanPerform(order))
            detail.Children.Add(ActionButton("Ghi nhận đã thực hiện", () =>
                SubmitAsync(() => desk.PerformAsync(order, scope)), true));
        if (desk.CanPay(order))
        {
            var amount = new TextBox { Header = "Thu lần này (đồng)", MaxLength = 25,
                PlaceholderText = "Một phần hoặc toàn bộ số còn lại" };
            var method = new ComboBox { Header = "Phương thức", MinWidth = 180 };
            method.Items.Add("Tiền mặt");
            method.Items.Add("Chuyển khoản");
            method.SelectedIndex = 0;
            var code = new TextBox { Header = "Mã giao dịch chuyển khoản", MaxLength = 100, Visibility = Visibility.Collapsed };
            Field("amount", amount);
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
            detail.Children.Add(ActionButton("Kiểm tra khoản thu", () => SubmitAsync(() =>
                desk.PayAsync(order, amount.Text, method.SelectedIndex == 1 ? "transfer" : "cash", code.Text, scope)), true));
        }
        if (desk.OrderingFor is not null)
            detail.Children.Add(ActionButton("Thêm chỉ định", () => { AddOrder(); return Task.CompletedTask; }));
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
