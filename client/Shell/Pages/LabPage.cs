using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed class LabPage : UserControl, IDisposable
{
    internal long? PrintId => !IsWorking && desk.Selected is { } d && d.Indicators.Any(i => i.Official is not null) ? d.Id : null;

    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly DialogGate dialogs;
    private readonly LabDesk desk;
    private readonly StackPanel orders = new() { Spacing = 8 }, detail = new() { Spacing = 10 };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly ScrollViewer listScroll, detailScroll;
    private readonly Button next;
    private long? after;
    private bool review;
    public bool IsWorking { get; private set; }
    public bool HasChanges { get; private set; }

    public LabPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace)
    {
        this.dialogs = dialogs;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new LabDesk(api, (title, text, action) =>
            AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, text, action, scope));
        var root = new Grid { RowSpacing = 8 };
        foreach (var unit in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, unit) });
        var bar = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        bar.Children.Add(ActionButton("Nhập và tra cứu", () => LoadAsync(false, null)));
        if (desk.Doctor) bar.Children.Add(ActionButton("Chờ bác sĩ duyệt", () => LoadAsync(true, null)));
        bar.Children.Add(ActionButton("Tải lại", () => LoadAsync(review, after)));
        next = ActionButton("Trang tiếp", () => LoadAsync(review, desk.Next));
        next.IsEnabled = false;
        bar.Children.Add(next);
        root.Children.Add(bar);
        Grid.SetRow(notice, 1);
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        root.Children.Add(notice);
        var columns = new Grid { ColumnSpacing = 12 };
        listScroll = Pane(columns, orders, 2);
        detailScroll = Pane(columns, detail, 3);
        Grid.SetRow(columns, 2);
        root.Children.Add(columns);
        Content = root;
        Loaded += InitialLoad;
    }

    private async void InitialLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= InitialLoad;
        await RunAsync(() => LoadAsync(false, null));
    }

    public Task<bool> ConfirmLeaveAsync(string action) => !HasChanges ? Task.FromResult(true) :
        AccountConfirmation.ShowAsync(dialogs, XamlRoot, action + "?",
            "Có kết quả chưa gửi. Thao tác này sẽ bỏ phần đang nhập trên máy trạm.", "Bỏ phần chưa gửi", scope);

    private async Task LoadAsync(bool approve, long? cursor)
    {
        if (!await ConfirmLeaveAsync("Đổi danh sách")) return;
        HasChanges = false;
        after = cursor;
        review = approve;
        next.IsEnabled = false;
        orders.Children.Clear();
        detail.Children.Clear();
        listScroll.ChangeView(null, 0, null, true);
        await desk.LoadAsync(review, after, scope);
        if (scope.IsCancellationRequested) return;
        next.IsEnabled = desk.Next.HasValue;
        orders.Children.Add(Title(review ? "Chờ bác sĩ duyệt" : "Chỉ định đã thực hiện"));
        if (desk.Orders.Count == 0) orders.Children.Add(Text("Không có chỉ định trong trang này."));
        foreach (var order in desk.Orders)
        {
            var button = ActionButton("", () => OpenAsync(order));
            var content = new StackPanel { Spacing = 5 };
            content.Children.Add(Text(order.Summary + $"\nChờ duyệt: {order.PendingCount} chỉ số"));
            foreach (var flag in order.PendingFlags) content.Children.Add(FlagBadge(flag));
            button.Content = content;
            button.HorizontalAlignment = HorizontalAlignment.Stretch;
            button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            AutomationProperties.SetName(button, order.Summary + $". Chờ duyệt: {order.PendingCount}. " +
                string.Join(", ", order.PendingFlags.Select(LabVersion.FlagLabel)));
            orders.Children.Add(button);
        }
        detail.Children.Add(Text(review ? "Chọn chỉ định để kiểm tra giá trị và cờ trước khi duyệt." :
            "Chọn chỉ định để nhập, xem lịch sử hoặc điều chỉnh kết quả."));
    }

    private async Task OpenAsync(LabOrder order, string? focus = null)
    {
        if (!await ConfirmLeaveAsync("Đổi chỉ định")) return;
        HasChanges = false;
        detail.Children.Clear();
        await desk.OpenAsync(order, scope);
        if (!scope.IsCancellationRequested) ShowIndicators(focus);
    }

    private void Heading()
    {
        detail.Children.Clear();
        detailScroll.ChangeView(null, 0, null, true);
        detail.Children.Add(Title(desk.Selected!.Summary));
    }

    private void ShowIndicators(string? focus = null)
    {
        Heading();
        var list = desk.Selected!.Indicators.Where(i => !review || i.Pending is not null).ToArray();
        if (list.Length == 0)
            detail.Children.Add(Text(review ? "Không còn chỉ số chờ duyệt." : "Chưa có chỉ số. Kiểm tra danh mục xét nghiệm."));
        // Preserve catalogue order except for the just-submitted result, so its server flag is in view.
        foreach (var item in list.OrderByDescending(i => i.Code == focus))
        {
            var card = new StackPanel { Spacing = 6 };
            card.Children.Add(Title(item.Description));
            if (!item.Active) card.Children.Add(Text("Mã đã ngừng dùng · Chỉ xử lý kết quả đã có."));
            if (item.Pending is { } pending)
            {
                AddVersion(card, pending, item.Official is null ? "Chờ duyệt" : "Điều chỉnh chờ duyệt");
                if (desk.CanApprove(item))
                    card.Children.Add(ActionButton("Duyệt bản #" + pending.Id, () =>
                        SubmitAsync(item, true, () => desk.ApproveAsync(item, scope)), true));
                else if (desk.Doctor)
                    card.Children.Add(Text("Bạn từng nhập hoặc sửa bản chờ này. Cần bác sĩ khác duyệt."));
            }
            if (item.Official is { } official) AddVersion(card, official, "Chính thức");
            if (!review && desk.CanEnter(item))
            {
                var action = item.Pending is not null ? "Sửa bản chờ" :
                    item.Official is not null ? "Điều chỉnh" : "Nhập kết quả";
                card.Children.Add(ActionButton(action, () => { Edit(item); return Task.CompletedTask; }));
            }
            if (item.History.Length > 0)
                card.Children.Add(ActionButton($"Lịch sử ({item.History.Length})", () =>
                {
                    Heading();
                    Back(item);
                    detail.Children.Add(Title(item.Code + " · Lịch sử phiên bản"));
                    foreach (var entry in item.History)
                        AddVersion(detail, entry, entry.Id == item.Pending?.Id ? "Chờ duyệt" :
                            entry.Id == item.Official?.Id ? "Chính thức" :
                            entry.ApprovedBy.HasValue ? "Đã duyệt trước đây" : "Bản chờ đã được thay");
                    return Task.CompletedTask;
                }));
            detail.Children.Add(new Border { Child = card, Style = (Style)Application.Current.Resources["ExamCard"] });
        }
    }

    private void Back(LabIndicator item) =>
        detail.Children.Add(ActionButton("Quay lại các chỉ số", async () =>
        {
            if (!await ConfirmLeaveAsync("Trở về danh sách chỉ số")) return;
            HasChanges = false;
            if (desk.NeedsReload) await LoadAsync(review, after);
            else ShowIndicators(item.Code);
        }));

    private void Edit(LabIndicator item)
    {
        Heading();
        Back(item);
        detail.Children.Add(Title(item.Description));
        if (item.Pending is { } pending) AddVersion(detail, pending, "Bản chờ hiện tại");
        if (item.Official is { } official) AddVersion(detail, official, "Chính thức · Giữ nguyên đến khi duyệt lại");
        var value = new TextBox
        {
            Header = "Kết quả mới · " + item.Unit, TextWrapping = TextWrapping.Wrap,
            PlaceholderText = item.ValueType == "number" ? $"Tối đa {item.Decimals} chữ số thập phân" : "Nhập nội dung",
            IsSpellCheckEnabled = false, IsTextPredictionEnabled = false
        };
        detail.Children.Add(value);
        var why = new TextBox { Header = "Lý do điều chỉnh (bắt buộc)", TextWrapping = TextWrapping.Wrap,
            IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        if (item.Official is not null && item.Pending is null) detail.Children.Add(why);
        void Changed(TextBox sender, TextBoxTextChangingEventArgs args) =>
            HasChanges = value.Text.Length > 0 || why.Text.Length > 0;
        value.TextChanging += Changed;
        why.TextChanging += Changed;
        var error = Text("");
        error.Foreground = BrushFor("ExamError");
        AutomationProperties.SetLiveSetting(error, AutomationLiveSetting.Polite);
        detail.Children.Add(error);
        detail.Children.Add(ActionButton("Gửi chờ duyệt", async () =>
        {
            error.Text = "";
            try { await SubmitAsync(item, false, () => desk.EnterAsync(item, value.Text, why.Text, scope)); }
            catch (LabError e) { error.Text = e.Message; throw; }
        }, true));
    }

    private async Task SubmitAsync(LabIndicator item, bool approval, Func<Task<long?>> send)
    {
        var selected = desk.Selected!;
        long? id = await send();
        if (id is null || scope.IsCancellationRequested) return;
        HasChanges = false;
        var message = approval ? $"Đã duyệt bản #{id}." : $"Đã gửi bản #{id} chờ duyệt.";
        try
        {
            await LoadAsync(review, after);
            if (scope.IsCancellationRequested) return;
            var row = desk.Orders.FirstOrDefault(x => x.Id == selected.Id);
            if (row is not null) await OpenAsync(row, item.Code);
            Notify(message, InfoBarSeverity.Success);
        }
        catch (Exception e) when (PageErrors.Expected(e) || e is LabError)
        {
            Notify(message + " Chưa tải lại được. Tải lại để đối chiếu, không gửi lại.", InfoBarSeverity.Warning);
        }
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = notice.IsOpen = false;
        try { await work(); }
        catch (Exception e) when (PageErrors.Expected(e) || e is LabError)
        {
            Notify(LabError.Explain(e), InfoBarSeverity.Error);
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

    private static void AddVersion(StackPanel parent, LabVersion version, string status)
    {
        parent.Children.Add(Text(status));
        parent.Children.Add(FlagBadge(version.Flag));
        parent.Children.Add(Text(version.Description));
    }

    private static Border FlagBadge(string flag)
    {
        var label = Text(LabVersion.FlagLabel(flag));
        var (ink, fill) = flag switch
        {
            "critical" => ("LabCriticalInk", "LabCriticalFill"),
            "normal" => ("AllergyNoneInk", "AllergyNoneFill"),
            "reference_missing" => ("ClinicWarningInk", "ClinicWarning"),
            _ => ("AllergyPresentInk", "AllergyPresentFill")
        };
        label.Foreground = BrushFor(ink);
        if (flag == "critical")
        {
            label.Style = (Style)Application.Current.Resources["ExamSectionTitle"];
            AutomationProperties.SetLiveSetting(label, AutomationLiveSetting.Assertive);
        }
        return new Border { Child = label, Padding = new Thickness(8, 4, 8, 4), Background = BrushFor(fill),
            CornerRadius = (CornerRadius)Application.Current.Resources["ControlCornerRadius"] };
    }

    private static Brush BrushFor(string key) => (Brush)Application.Current.Resources[key];

    private Button ActionButton(string label, Func<Task> action, bool sensitive = false)
    {
        var button = new Button { Content = label };
        if (sensitive) PrescriptionWarningDialog.SuppressEnter(button);
        button.Click += async (_, _) => await RunAsync(action);
        return button;
    }

    private static ScrollViewer Pane(Grid host, StackPanel content, int size)
    {
        var scroll = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto };
        var card = new Border { Child = scroll, Style = (Style)Application.Current.Resources["ExamCard"] };
        Grid.SetColumn(card, host.Children.Count);
        host.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(size, GridUnitType.Star) });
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
