using System.Security.Cryptography;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using Microsoft.UI.Xaml.Media.Imaging;
using MinhDuc.Core;
using Windows.Storage.Pickers;
using Windows.Storage.Streams;
using WinRT.Interop;

namespace MinhDuc.Shell.Pages;

internal sealed partial class ImagingPage : UserControl, IDisposable
{
    internal long? PrintId => !IsWorking && desk.Selected is { Official: not null } d ? d.Id : null;

    private readonly Window window;
    private readonly DialogGate dialogs;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly ImagingDesk desk;
    private readonly StackPanel orders = new() { Spacing = 8 }, detail = new() { Spacing = 10 };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly ScrollViewer listScroll, detailScroll;
    private readonly Button next;
    private Button? approveButton;
    private readonly List<(string Id, TextBlock Status)> badges = [];
    private bool review;
    private long? after;
    public bool IsWorking { get; private set; }
    public bool HasChanges { get; private set; }

    public ImagingPage(Window window, ClinicApi api, DialogGate dialogs, CancellationToken workspace)
    {
        this.window = window;
        this.dialogs = dialogs;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        desk = new ImagingDesk(api, (title, text, action) =>
            AccountConfirmation.ShowAsync(dialogs, XamlRoot, title, text, action, scope));
        var root = new Grid { RowSpacing = 8 };
        foreach (var unit in new[] { GridUnitType.Auto, GridUnitType.Auto, GridUnitType.Star })
            root.RowDefinitions.Add(new RowDefinition { Height = new GridLength(1, unit) });
        var bar = Row();
        bar.Children.Add(ActionButton("Soạn và tra cứu", () => LoadAsync(false, null)));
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
            "Nội dung và lựa chọn ảnh chưa lưu sẽ bị bỏ trên máy trạm.", "Bỏ thay đổi", scope);

    private async Task LoadAsync(bool approve, long? cursor)
    {
        if (!await ConfirmLeaveAsync("Đổi danh sách")) return;
        HasChanges = false;
        after = cursor;
        review = approve;
        next.IsEnabled = false;
        orders.Children.Clear();
        badges.Clear();
        detail.Children.Clear();
        listScroll.ChangeView(null, 0, null, true);
        await desk.LoadAsync(review, after, scope);
        if (scope.IsCancellationRequested) return;
        next.IsEnabled = desk.Next.HasValue;
        orders.Children.Add(Title(review ? "Phiếu chờ duyệt" : "Chỉ định CĐHA đã thực hiện"));
        if (desk.Orders.Count == 0) orders.Children.Add(Text("Không có chỉ định trong trang này."));
        foreach (var row in desk.Orders)
        {
            var button = ActionButton("", () => OpenAsync(row));
            var label = row.Summary + (row.Pending ? "\nChờ bác sĩ duyệt" : "");
            button.Content = Text(label);
            button.HorizontalAlignment = button.HorizontalContentAlignment = HorizontalAlignment.Stretch;
            AutomationProperties.SetName(button, label);
            orders.Children.Add(button);
        }
        detail.Children.Add(Text(review ? "Chọn phiếu để xem ảnh, đối chiếu kết luận và duyệt." :
            "Chọn chỉ định để tải ảnh, soạn phiếu hoặc tra cứu phiên bản."));
    }

    private async Task OpenAsync(ImagingOrder order)
    {
        if (!await ConfirmLeaveAsync("Đổi chỉ định")) return;
        HasChanges = false;
        detail.Children.Clear();
        badges.Clear();
        await desk.OpenAsync(order, scope);
        if (!scope.IsCancellationRequested) Show();
    }

    private void Heading()
    {
        detail.Children.Clear();
        badges.Clear();
        approveButton = null;
        detailScroll.ChangeView(null, 0, null, true);
        detail.Children.Add(Title(desk.Selected!.Summary));
    }

    private void Show()
    {
        Heading();
        var info = desk.Selected!;
        EcgFiles(info);
        if (!review)
        {
            detail.Children.Add(ActionButton("Tải ảnh JPEG / PNG lên", UploadAsync, true));
            if (info.Latest is { } latest)
            {
                var label = latest.Status == "approved" ? "Tạo bản điều chỉnh" :
                    latest.Status == "submitted" ? "Sửa thành bản mới" : "Sửa nháp";
                detail.Children.Add(ActionButton(label, () => EditAsync(latest.Template)));
            }
            else if (info.Templates.Length == 0)
                detail.Children.Add(Text("Chưa nạp mẫu cho dịch vụ này. Liên hệ quản lý để nạp mẫu trước khi tạo nháp."));
            else
            {
                detail.Children.Add(Title("Chọn mẫu để soạn phiếu"));
                foreach (var template in info.Templates)
                    detail.Children.Add(ActionButton(template.Code + " · " + template.Name, () => EditAsync(template)));
            }
        }
        if (info.Pending is { } current && (!review || current.Status == "submitted"))
        {
            Version(current, info.Official is null ? "Bản mới nhất" : "Điều chỉnh · Chưa thay bản chính thức");
            if (desk.CanApprove)
            {
                var action = desk.IsSelfApproval ? "Tự duyệt siêu âm" : "Duyệt";
                approveButton = ActionButton($"{action} · Bản #{current.Id}", async () =>
                {
                    if (await desk.ApproveAsync(scope) is long id) await RefreshAsync($"Đã duyệt bản #{id}.");
                }, true);
                detail.Children.Add(approveButton);
            }
            else if (desk.Doctor && current.Status == "submitted")
                detail.Children.Add(Text("Cần bác sĩ khác không tham gia soạn bản này duyệt."));
        }
        else if (review) detail.Children.Add(Text("Phiếu không còn chờ duyệt. Tải lại hàng chờ."));
        if (info.Official is { } official) Version(official, "Chính thức · Chỉ đọc");
        if (info.History.Length != 0)
            detail.Children.Add(ActionButton($"Lịch sử phiên bản ({info.History.Length})", () =>
            {
                Heading();
                Back();
                foreach (var version in info.History)
                    Version(version, version.Id == info.Official?.Id ? "Chính thức" :
                        version.Id == info.Pending?.Id ? "Đang xử lý" : "Bản trước");
                return Task.CompletedTask;
            }));
        if (!review)
        {
            detail.Children.Add(Title($"Ảnh của chỉ định ({info.Images.Length})"));
            detail.Children.Add(Text("Tải ảnh lên chưa gắn ảnh vào phiếu. Mở bản nháp để chọn ảnh và thứ tự."));
            foreach (var image in info.Images) PreviewRow(detail, image);
        }
    }

    private void Version(ImagingVersion version, string label)
    {
        var card = new StackPanel { Spacing = 6 };
        card.Children.Add(Title(version.Snapshot?.SelfApproved == true ? $"{label} · TỰ DUYỆT" : label));
        if (version.Snapshot is { } snapshot) card.Children.Add(Text(snapshot.Label));
        card.Children.Add(Text(version.Audit));
        foreach (var section in version.Template.Sections)
            card.Children.Add(Text($"{section.Label}: {version.Fields.GetValueOrDefault(section.Key, "")}"));
        for (var i = 0; i < version.ImageIds.Length; i++)
            PreviewRow(card, desk.Selected!.Image(version.ImageIds[i]), $"Ảnh {i + 1} · ");
        detail.Children.Add(new Border { Child = card, Style = (Style)Application.Current.Resources["ExamCard"] });
    }

    private void Back() => detail.Children.Add(ActionButton("Quay lại chỉ định", async () =>
    {
        if (!await ConfirmLeaveAsync("Trở về chỉ định")) return;
        HasChanges = false;
        if (desk.NeedsReload) await LoadAsync(review, after);
        else Show();
    }));

    private Task EditAsync(ImagingTemplate template)
    {
        var draft = desk.Edit(template);
        Heading();
        Back();
        detail.Children.Add(Title($"{template.Code} · {template.Name}"));
        detail.Children.Add(Text("* Bắt buộc khi gửi duyệt. Có thể lưu nháp khi chưa đủ mục hoặc ảnh."));
        if (draft.RequiresReason)
        {
            detail.Children.Add(Text("Bản đã duyệt giữ hiệu lực đến khi bản điều chỉnh được duyệt."));
            detail.Children.Add(Input("Lý do điều chỉnh (bắt buộc)", "", value => draft.Reason = value));
        }
        else if (desk.Selected?.Pending?.Reason is string reason) detail.Children.Add(Text("Lý do điều chỉnh: " + reason));
        foreach (var section in template.Sections)
            detail.Children.Add(Input(section.Label + (section.Mandatory ? " *" : ""),
                draft.Fields.GetValueOrDefault(section.Key, ""), value => draft.Fields[section.Key] = value));
        if (desk.Selected is { Modality: "ecg" } info)
            detail.Children.Add(Text($"Đã gắn {info.EcgFiles.Length} PDF điện tim. Lưu nháp rồi quay lại chỉ định nếu cần tải thêm."));
        var photos = new StackPanel { Spacing = 6 };
        detail.Children.Add(photos);
        Attachments(photos, draft);
        var actions = Row();
        foreach (var submit in new[] { false, true })
            actions.Children.Add(ActionButton(submit ? "Gửi duyệt" : "Lưu nháp", async () =>
            {
                if (await desk.SaveAsync(draft, submit, scope) is long id)
                    await RefreshAsync(submit ? $"Đã gửi bản #{id} chờ duyệt." : $"Đã lưu nháp #{id}.");
            }, true));
        detail.Children.Add(actions);
        return Task.CompletedTask;
    }

    private TextBox Input(string label, string initial, Action<string> update)
    {
        var box = new TextBox { Header = label, Text = initial, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap,
            MinHeight = 80, IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        box.TextChanging += (sender, _) => { update(sender.Text); HasChanges = true; };
        return box;
    }

    private void Attachments(StackPanel host, ImagingDraft draft)
    {
        badges.Clear();
        host.Children.Clear();
        host.Children.Add(Title($"Ảnh trên phiếu ({draft.ImageIds.Count})"));
        host.Children.Add(Text("Muốn tải thêm ảnh? Lưu nháp rồi chọn Tải ảnh lên ở chỉ định."));
        var selected = draft.ImageIds;
        var info = desk.Selected!;
        foreach (var image in selected.Select(info.Image).Concat(info.Images.Where(x => !selected.Contains(x.Id))))
        {
            var at = selected.IndexOf(image.Id);
            PreviewRow(host, image, at < 0 ? "Chưa gắn · " : $"Ảnh {at + 1} · ");
            var actions = Row();
            void Change(string label, Action change) => actions.Children.Add(ActionButton(label, () =>
            {
                change();
                HasChanges = true;
                Attachments(host, draft);
                return Task.CompletedTask;
            }, true));
            if (at < 0) Change("Gắn vào phiếu", () => selected.Add(image.Id));
            else
            {
                Change("Gỡ khỏi phiếu", () => selected.RemoveAt(at));
                if (at > 0) Change("Lên", () => (selected[at - 1], selected[at]) = (selected[at], selected[at - 1]));
                if (at + 1 < selected.Count)
                    Change("Xuống", () => (selected[at + 1], selected[at]) = (selected[at], selected[at + 1]));
            }
            host.Children.Add(actions);
        }
    }

    private async Task UploadAsync()
    {
        var picker = new FileOpenPicker();
        InitializeWithWindow.Initialize(picker, WindowNative.GetWindowHandle(window));
        foreach (var type in new[] { ".jpeg", ".jpg", ".png" }) picker.FileTypeFilter.Add(type);
        var picked = await picker.PickSingleFileAsync();
        if (picked is null || scope.IsCancellationRequested) return;
        using var stream = await picked.OpenReadAsync();
        var size = stream.Size;
        if (size is 0 or > ImagingDesk.MaxUpload) throw new ImagingError("Chọn ảnh JPEG hoặc PNG không rỗng, tối đa 8 MiB.");
        using var reader = new DataReader(stream);
        if (await reader.LoadAsync((uint)size) != size || stream.Size != size)
            throw new ImagingError("Không đọc đủ ảnh. Kiểm tra lại tệp đã chọn.");
        var bytes = new byte[(int)size];
        string? id;
        try
        {
            reader.ReadBytes(bytes);
            id = await desk.UploadAsync(bytes, picked.FileType, scope);
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
        if (id is not null) await RefreshAsync($"Đã ghi nhận ảnh {id[..8]}. Mở nháp để gắn ảnh.");
    }

    private void PreviewRow(StackPanel host, ImagingImage image, string prefix = "")
    {
        host.Children.Add(Text(prefix + image.Label + "\nSHA-256: " + image.Sha256));
        var status = Text("");
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        badges.Add((image.Id, status));
        host.Children.Add(status);
        Integrity(image.Id);
        host.Children.Add(ActionButton("Xem ảnh và kiểm SHA-256", () => PreviewAsync(image)));
    }

    private void Integrity(string id)
    {
        foreach (var badge in badges.Where(b => b.Id == id))
            badge.Status.Text = desk.Integrity(id) switch
            {
                true => "SHA-256 khớp khi xem",
                false => "Lỗi toàn vẹn SHA-256 · Không sử dụng ảnh",
                null => "Chưa kiểm tra SHA-256 ở máy trạm"
            };
    }

    private async Task PreviewAsync(ImagingImage image)
    {
        byte[] bytes;
        try { bytes = await desk.ViewAsync(image, scope); }
        finally
        {
            Integrity(image.Id);
            if (approveButton is not null) approveButton.IsEnabled = desk.CanApprove;
        }
        var bitmap = new BitmapImage();
        try
        {
            using var memory = new InMemoryRandomAccessStream();
            using (var writer = new DataWriter(memory))
            {
                writer.WriteBytes(bytes);
                await writer.StoreAsync();
                writer.DetachStream();
            }
            memory.Seek(0);
            await bitmap.SetSourceAsync(memory);
        }
        finally { CryptographicOperations.ZeroMemory(bytes); }
        if (scope.IsCancellationRequested) return;
        var photo = new Image { Source = bitmap, Stretch = Stretch.Uniform, MaxWidth = 440, MaxHeight = 360 };
        AutomationProperties.SetName(photo, "Ảnh " + image.Label);
        var zoom = new ScrollViewer
        {
            Content = photo, ZoomMode = ZoomMode.Enabled, MaxHeight = 380,
            HorizontalScrollBarVisibility = ScrollBarVisibility.Auto,
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto
        };
        await dialogs.ShowAsync(new ContentDialog { XamlRoot = XamlRoot, Title = image.Label + " · SHA-256 khớp",
            Content = zoom, CloseButtonText = "Quay lại", DefaultButton = ContentDialogButton.Close });
    }

    private async Task RefreshAsync(string message)
    {
        HasChanges = false;
        var selected = desk.Selected!.Id;
        try
        {
            await LoadAsync(review, after);
            if (scope.IsCancellationRequested) return;
            if (desk.Orders.FirstOrDefault(o => o.Id == selected) is { } row) await OpenAsync(row);
            Notify(message, InfoBarSeverity.Success);
        }
        catch (Exception e) when (PageErrors.Expected(e) || e is ImagingError)
        {
            Notify(message + " Chưa tải lại được. Tải lại để kiểm tra, không gửi lại.", InfoBarSeverity.Warning);
        }
    }

    private async Task RunAsync(Func<Task> work)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = notice.IsOpen = false;
        try { await work(); }
        catch (Exception e) when (PageErrors.Expected(e) || e is ImagingError)
        {
            Notify(ImagingError.Explain(e), InfoBarSeverity.Error);
        }
        catch (Exception e) when (e is IOException or UnauthorizedAccessException or
            System.Runtime.InteropServices.COMException or NotSupportedException)
        {
            Notify("Không mở được tệp. Kiểm tra định dạng và quyền truy cập.", InfoBarSeverity.Error);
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

    private static StackPanel Row() => new() { Orientation = Orientation.Horizontal, Spacing = 8 };
    private static TextBlock Text(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static TextBlock Title(string text) =>
        new() { Text = text, TextWrapping = TextWrapping.Wrap, Style = (Style)Application.Current.Resources["ExamSectionTitle"] };

    public void Dispose()
    {
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
