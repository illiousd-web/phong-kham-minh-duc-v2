using System.Text.Json;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

// Catalogue administration is a server-local operation. This page has only GET actions.
internal sealed class CatalogPage : UserControl, IDisposable
{
    private static readonly Dictionary<string, string> Kinds = new()
    {
        ["province"] = "Tỉnh / thành", ["commune"] = "Xã / phường", ["ethnicity"] = "Dân tộc",
        ["occupation"] = "Nghề nghiệp", ["clinical_index"] = "Chỉ số CLS / LOINC",
        ["technical_pl01"] = "Kỹ thuật PL01", ["technical_pl02"] = "Kỹ thuật PL02"
    };
    private readonly ClinicApi api;
    private readonly CancellationTokenSource lifetime;
    private readonly CancellationToken scope;
    private readonly InfoBar status = new() { IsClosable = false };
    private readonly ComboBox kind = new() { Header = "Loại danh mục" };
    private readonly ComboBox version = new() { Header = "Tra theo phiên bản" };
    private readonly TextBox province = Input("Mã tỉnh của xã / phường"), query = Input("Mã, tên hoặc tên gọi khác");
    private readonly CheckBox inactive = new() { Content = "Gồm cả mã ngừng dùng" };
    private readonly StackPanel result = new() { Spacing = 7 }, versions = new() { Spacing = 9 };
    private readonly Button more, nextVersion;
    private int offset, versionOffset;
    public bool IsWorking { get; private set; }

    public CatalogPage(ClinicApi api, CancellationToken workspace)
    {
        this.api = api;
        lifetime = CancellationTokenSource.CreateLinkedTokenSource(workspace);
        scope = lifetime.Token;
        var layout = new Grid { RowSpacing = 8 };
        layout.RowDefinitions.Add(new RowDefinition { Height = GridLength.Auto });
        layout.RowDefinitions.Add(new RowDefinition());
        AutomationProperties.SetLiveSetting(status, AutomationLiveSetting.Polite);
        layout.Children.Add(status);
        var columns = new Grid { ColumnSpacing = 12 };
        Grid.SetRow(columns, 1);
        layout.Children.Add(columns);
        var left = Column(columns, "Tra cứu · Chỉ đọc");
        foreach (var (key, name) in Kinds)
            if (NavigationPolicy.AllowsCatalog(key, api.User.Roles))
                kind.Items.Add(new ComboBoxItem { Tag = key, Content = name });
        kind.SelectedIndex = 0;
        left.Children.Add(kind);
        left.Children.Add(version);
        version.SelectionChanged += (_, _) =>
        {
            var current = (version.SelectedItem as ComboBoxItem)?.Tag is not CatalogVersion;
            inactive.IsEnabled = current;
            inactive.Content = current ? "Gồm cả mã ngừng dùng" : "Bản cũ gồm cả mã đã ngừng dùng";
            ClearSearch();
        };
        province.Visibility = Visibility.Collapsed;
        province.MaxLength = 2;
        query.MaxLength = 100;
        left.Children.Add(province);
        left.Children.Add(query);
        left.Children.Add(inactive);
        var buttons = new StackPanel { Spacing = 8, Orientation = Orientation.Horizontal };
        buttons.Children.Add(ActionButton("Tìm", () => SearchAsync(0)));
        more = ActionButton("Trang tiếp", () => SearchAsync(offset));
        more.IsEnabled = false;
        buttons.Children.Add(more);
        left.Children.Add(buttons);
        left.Children.Add(result);
        var right = Column(columns, "Phiên bản đã nạp");
        var actions = new StackPanel { Spacing = 8, Orientation = Orientation.Horizontal };
        nextVersion = ActionButton("Trang tiếp", () => VersionsAsync(versionOffset));
        nextVersion.IsEnabled = false;
        actions.Children.Add(ActionButton("Tải lại phiên bản", () => VersionsAsync(0)));
        actions.Children.Add(nextVersion);
        right.Children.Add(actions);
        right.Children.Add(versions);
        kind.SelectionChanged += async (_, _) =>
        {
            province.Visibility = Kind == "commune" ? Visibility.Visible : Visibility.Collapsed;
            ClearSearch();
            await RunAsync(() => VersionsAsync(0));
        };
        inactive.Click += (_, _) => ClearSearch();
        query.TextChanging += (_, _) => ClearSearch();
        province.TextChanging += (_, _) => ClearSearch();
        Content = layout;
        Loaded += FirstLoad;
    }

    private async void FirstLoad(object sender, RoutedEventArgs args)
    {
        Loaded -= FirstLoad;
        await RunAsync(() => VersionsAsync(0));
    }

    private string Kind => (string)((ComboBoxItem)kind.SelectedItem).Tag;
    private static TextBox Input(string header) => new() { Header = header, IsSpellCheckEnabled = false,
        IsTextPredictionEnabled = false };
    private static TextBlock Label(string text) => new() { Text = text, TextWrapping = TextWrapping.Wrap };
    private static StackPanel Column(Grid grid, string title)
    {
        var content = new StackPanel { Spacing = 9 };
        var heading = Label(title);
        heading.Style = (Style)Application.Current.Resources["ExamSectionTitle"];
        content.Children.Add(heading);
        var card = new Border { Style = (Style)Application.Current.Resources["ExamCard"],
            Child = new ScrollViewer { Content = content, VerticalScrollBarVisibility = ScrollBarVisibility.Auto } };
        Grid.SetColumn(card, grid.Children.Count);
        grid.ColumnDefinitions.Add(new ColumnDefinition());
        grid.Children.Add(card);
        return content;
    }

    private Button ActionButton(string text, Func<Task> action)
    {
        var button = new Button { Content = text };
        button.Click += async (_, _) => await RunAsync(action);
        return button;
    }

    private async Task RunAsync(Func<Task> action)
    {
        if (IsWorking || scope.IsCancellationRequested) return;
        IsWorking = true;
        IsEnabled = status.IsOpen = false;
        try { await action(); }
        catch (Exception error) when (PageErrors.Expected(error))
        {
            if (scope.IsCancellationRequested) return;
            status.Message = error switch
            {
                ClinicProblem { Status: 422 } e => e.Problem?.Message ?? "Kiểm tra mã tỉnh và từ khóa.",
                ArgumentException => "Nhập mã tỉnh tương ứng với xã / phường.",
                _ => PageErrors.Text(error)
            };
            status.Severity = InfoBarSeverity.Error;
            status.IsOpen = true;
        }
        finally
        {
            IsWorking = false;
            if (!scope.IsCancellationRequested) IsEnabled = true;
        }
    }

    private void ClearSearch()
    {
        offset = 0;
        result.Children.Clear();
        more.IsEnabled = false;
    }

    private static TextBlock Row(CatalogItem item)
    {
        var parts = new List<string> { $"{item.Code} · {item.Name} · Bản {item.VersionId}" };
        if (!item.Active) parts.Add("Ngừng dùng");
        if (item.ParentCode is string code) parts.Add("Tỉnh " + code);
        if (!string.IsNullOrEmpty(item.Aliases)) parts.Add(item.Aliases);
        if (item.Details.ValueKind == JsonValueKind.Object)
            foreach (var field in item.Details.EnumerateObject())
                parts.Add($"{field.Name}: {field.Value}");
        foreach (var link in item.Links ?? [])
            parts.Add($"PL01 {link.Fragment}: " + (link.NeedsReview ? "Cần kiểm tra" : "Đã khớp"));
        return Label(string.Join(" · ", parts));
    }

    private async Task SearchAsync(int start)
    {
        ClearSearch();
        var selected = (version.SelectedItem as ComboBoxItem)?.Tag as CatalogVersion;
        var page = await api.CatalogAsync(Kind, province.Text, query.Text, start, selected is not null || inactive.IsChecked == true,
            scope, selected?.Id);
        if (scope.IsCancellationRequested) return;
        offset = start + page.Items.Length;
        result.Children.Add(Label(page.Items.Length == 0 ? "Không tìm thấy mã." : $"{start + 1}–{offset} / {page.Total}"));
        foreach (var row in page.Items) result.Children.Add(Row(row));
        more.IsEnabled = offset < page.Total;
    }

    private async Task VersionsAsync(int start)
    {
        versions.Children.Clear();
        version.Items.Clear();
        version.Items.Add(new ComboBoxItem { Content = "Hiện hành" });
        version.SelectedIndex = 0;
        nextVersion.IsEnabled = false;
        var page = await api.CatalogVersionsAsync(Kind, start, scope);
        if (scope.IsCancellationRequested) return;
        versionOffset = start + page.Items.Length;
        versions.Children.Add(Label(page.Items.Length == 0 ? "Chưa có phiên bản." : $"{start + 1}–{versionOffset} / {page.Total}"));
        foreach (var item in page.Items)
        {
            version.Items.Add(new ComboBoxItem { Content = $"Bản {item.Id} · {item.EffectiveFrom}", Tag = item });
            var time = item.ImportedAt.ToOffset(TimeSpan.FromHours(7));
            versions.Children.Add(Label($"Bản {item.Id} · {item.SourceDoc} · {item.RowCount} dòng\n" +
                $"Hiệu lực từ {item.EffectiveFrom} · Nạp {time:dd/MM/yyyy HH:mm} (VN) · Người nạp #{item.ImportedBy}\n" +
                $"SHA-256: {item.Sha256}"));
        }
        nextVersion.IsEnabled = versionOffset < page.Total;
    }

    public void Dispose()
    {
        lifetime.Cancel();
        lifetime.Dispose();
    }
}
