using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal sealed class PaperDefaultsPage : UserControl, IDisposable
{
    private readonly ClinicApi api;
    private readonly DialogGate dialogs;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly StackPanel choices = new() { Spacing = 8 };
    private readonly InfoBar notice = new() { IsClosable = false };
    private readonly Button save = new() { Content = "Lưu thay đổi", IsEnabled = false };
    private readonly Dictionary<PaperDefault, ComboBox> selectors = [];
    private static readonly PrintPaper[] Sizes = [PrintPaper.A4, PrintPaper.A5, PrintPaper.F4];
    public bool IsWorking { get; private set; }
    public bool HasChanges => selectors.Any(row => row.Value.SelectedIndex != Array.IndexOf(Sizes, row.Key.Paper));

    public PaperDefaultsPage(ClinicApi api, DialogGate dialogs, CancellationToken workspace)
    {
        this.api = api;
        this.dialogs = dialogs;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        var layout = new Grid { RowSpacing = 10 };
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new RowDefinition());
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        var heading = new StackPanel { Spacing = 8 };
        heading.Children.Add(new TextBlock
        {
            Text = "Áp dụng cho lần xem trước tiếp theo trên mọi máy trạm. Người in vẫn có thể đổi khổ cho từng lần in.",
            TextWrapping = TextWrapping.Wrap
        });
        AutomationProperties.SetLiveSetting(notice, AutomationLiveSetting.Polite);
        heading.Children.Add(notice);
        layout.Children.Add(heading);
        var card = new Border
        {
            Style = (Style)Application.Current.Resources["ExamCard"],
            Child = new ScrollViewer { Content = choices, VerticalScrollBarVisibility = ScrollBarVisibility.Auto }
        };
        Grid.SetRow(card, 1);
        layout.Children.Add(card);
        var actions = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        var reload = new Button { Content = "Tải lại" };
        reload.Click += async (_, _) => await RunAsync(false);
        PrescriptionWarningDialog.SuppressEnter(save);
        save.Click += async (_, _) => await RunAsync(true);
        actions.Children.Add(reload);
        actions.Children.Add(save);
        Grid.SetRow(actions, 2);
        layout.Children.Add(actions);
        Content = layout;
        Loaded += FirstLoad;
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        await RunAsync(false);
    }

    private void Bind(PaperDefault[] current)
    {
        selectors.Clear();
        choices.Children.Clear();
        foreach (var item in current)
        {
            var row = new Grid { ColumnSpacing = 12, Margin = new Thickness(0, 0, 16, 0) };
            row.ColumnDefinitions.Add(new ColumnDefinition());
            row.ColumnDefinitions.Add(new ColumnDefinition { Width = GridLength.Auto });
            row.Children.Add(new TextBlock
            {
                Text = item.Label, VerticalAlignment = VerticalAlignment.Center, TextWrapping = TextWrapping.Wrap
            });
            var picker = new ComboBox { Width = 215 };
            AutomationProperties.SetName(picker, $"Khổ giấy: {item.Label}");
            foreach (var size in Sizes) picker.Items.Add(size.Label());
            picker.SelectedIndex = Array.IndexOf(Sizes, item.Paper);
            selectors.Add(item, picker);
            picker.SelectionChanged += (_, _) =>
            {
                notice.IsOpen = false;
                save.IsEnabled = HasChanges && selectors.Values.All(p => p.SelectedIndex >= 0);
            };
            Grid.SetColumn(picker, 1);
            row.Children.Add(picker);
            choices.Children.Add(row);
        }
        save.IsEnabled = false;
    }

    public async Task<bool> ConfirmLeaveAsync(string action) =>
        !HasChanges || await AccountConfirmation.ShowAsync(dialogs, XamlRoot, action + "?",
            "Thay đổi khổ giấy chưa lưu sẽ bị bỏ.", "Bỏ thay đổi", scope);

    private async Task RunAsync(bool saving)
    {
        if (IsWorking || dialogs.IsOpen || scope.IsCancellationRequested || (saving && !save.IsEnabled)) return;
        IsWorking = true;
        IsEnabled = false;
        try
        {
            if (!saving)
            {
                if (!await ConfirmLeaveAsync("Tải lại")) return;
                Bind(await api.ReadPaperDefaultsAsync(scope));
                notice.IsOpen = false;
                return;
            }
            var changes = selectors.Select(row => row.Key with { Paper = Sizes[row.Value.SelectedIndex] })
                .Except(selectors.Keys).ToArray();
            if (changes.Length == 0) return;
            var summary = string.Join("\n", changes.Select(change => $"{change.Label}: {change.Paper}"));
            if (!await AccountConfirmation.ShowAsync(dialogs, XamlRoot, "Lưu khổ giấy mặc định?",
                summary + "\nKhông thay đổi các bản đã cấp.", "Xác nhận lưu", scope)) return;
            // One PATCH for all changed kinds. Rebuild only from a complete, verified server response.
            Bind(await api.SavePaperDefaultsAsync(changes, scope));
            notice.Severity = InfoBarSeverity.Success;
            notice.Message = $"Đã lưu khổ giấy cho {changes.Length} loại chứng từ.";
            notice.IsOpen = true;
        }
        catch (Exception e) when (PageErrors.Expected(e))
        {
            if (scope.IsCancellationRequested) return;
            notice.Severity = InfoBarSeverity.Error;
            notice.Message = e switch
            {
                ClinicProblem { Status: 400 or 422 } => "Thông tin khổ giấy không hợp lệ. Hãy chọn A4, A5 hoặc F4.",
                ClinicProblem { Status: 401 or 403 } => PageErrors.Text(e),
                _ when saving => "Chưa xác nhận được kết quả lưu. Tải lại để kiểm tra trước khi thay đổi tiếp.",
                _ => PageErrors.Text(e)
            };
            notice.IsOpen = true;
            if (saving)
            {
                save.IsEnabled = false;
                foreach (var picker in selectors.Values) picker.IsEnabled = false;
            }
        }
        finally
        {
            IsWorking = false;
            if (!scope.IsCancellationRequested) IsEnabled = true;
        }
    }

    public void Dispose()
    {
        lifetime.Cancel();
        lifetime.Dispose();
        selectors.Clear();
        choices.Children.Clear();
    }
}
