using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Automation.Peers;
using Microsoft.UI.Xaml.Controls;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal static class IcdPicker
{
    public static async Task<IcdItem?> ShowAsync(ClinicApi api, DialogGate dialogs, XamlRoot? root,
                                                  CancellationToken scope)
    {
        if (root is null || scope.IsCancellationRequested) return null;
        using var lifetime = CancellationTokenSource.CreateLinkedTokenSource(scope);
        var ct = lifetime.Token;
        var query = new TextBox { Header = "Mã hoặc tên ICD", IsSpellCheckEnabled = false, IsTextPredictionEnabled = false };
        var search = new Button { Content = "Tìm" };
        var more = new Button { Content = "Trang tiếp", IsEnabled = false };
        var controls = new StackPanel { Orientation = Orientation.Horizontal, Spacing = 8 };
        controls.Children.Add(search);
        controls.Children.Add(more);
        var list = new ListView { Height = 240, SelectionMode = ListViewSelectionMode.Single };
        AutomationProperties.SetName(list, "Kết quả từ danh mục ICD máy chủ");
        var message = new TextBlock { TextWrapping = TextWrapping.Wrap };
        AutomationProperties.SetLiveSetting(message, AutomationLiveSetting.Polite);
        var panel = new StackPanel { Spacing = 8 };
        panel.Children.Add(query);
        panel.Children.Add(controls);
        panel.Children.Add(message);
        panel.Children.Add(list);
        var dialog = new ContentDialog
        {
            XamlRoot = root, Title = "Tra danh mục ICD", Content = panel,
            CloseButtonText = "Đóng", PrimaryButtonText = "Chọn mã", IsPrimaryButtonEnabled = false
        };
        string? next = null;
        string lastQuery = "";
        bool loading = false;
        async Task SearchAsync(bool continuePage)
        {
            if (loading || ct.IsCancellationRequested) return;
            loading = true;
            search.IsEnabled = more.IsEnabled = dialog.IsPrimaryButtonEnabled = false;
            list.Items.Clear();
            message.Text = "Đang tìm…";
            try
            {
                var q = continuePage ? lastQuery : query.Text.Trim();
                var result = await api.SearchIcdAsync(q, continuePage ? next : null, ct);
                if (ct.IsCancellationRequested) return;
                lastQuery = q;
                next = result.Cursor;
                foreach (var item in result.Items)
                {
                    var row = new ListViewItem { Tag = item, Content = item.Code + " · " + item.Name };
                    list.Items.Add(row);
                }
                message.Text = result.Items.Length == 0 ? "Không tìm thấy mã ICD." : "";
            }
            catch (Exception e) when (PageErrors.Expected(e))
            {
                if (!ct.IsCancellationRequested) message.Text = PageErrors.Text(e);
                next = null;
            }
            finally
            {
                loading = false;
                if (!ct.IsCancellationRequested)
                {
                    search.IsEnabled = true;
                    more.IsEnabled = next is not null;
                }
            }
        }
        list.SelectionChanged += (_, _) => dialog.IsPrimaryButtonEnabled = !loading && list.SelectedItem is not null;
        search.Click += async (_, _) => await SearchAsync(false);
        more.Click += async (_, _) => await SearchAsync(true);
        var result = await dialogs.ShowAsync(dialog);
        lifetime.Cancel();
        return result == ContentDialogResult.Primary && list.SelectedItem is ListViewItem { Tag: IcdItem selected }
            ? selected : null;
    }
}
