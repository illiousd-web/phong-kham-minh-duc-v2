using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;

namespace MinhDuc.Shell.Pages;

internal static class AccountConfirmation
{
    private const string Back = "Quay lại";

    internal static async Task<bool> ShowAsync(DialogGate gate, XamlRoot? root,
        string title, string details, string? action, CancellationToken scope)
    {
        if (root is null || scope.IsCancellationRequested) return false;
        var content = new StackPanel { Spacing = 16 };
        // K11/K13: make long lists scrollable without pushing the safe button off screen.
        var scroll = new ScrollViewer
        {
            Content = new TextBlock { Text = details, TextWrapping = TextWrapping.Wrap },
            VerticalScrollBarVisibility = ScrollBarVisibility.Auto, MaxHeight = 290, IsTabStop = false
        };
        content.Children.Add(scroll);
        var dialog = new ContentDialog
        {
            XamlRoot = root, Title = title, Content = content,
            CloseButtonText = Back, DefaultButton = ContentDialogButton.Close
        };
        PrescriptionWarningDialog.SuppressEnter(dialog);
        PrescriptionWarningDialog.SuppressEnter(content);
        var accepted = false;
        if (action is not null)
        {
            var execute = new Button { Content = action, IsEnabled = false, IsTabStop = false };
            AutomationProperties.SetHelpText(execute, "Chọn bằng chuột hoặc phím cách. Enter không thực thi.");
            PrescriptionWarningDialog.SuppressEnter(execute);
            content.Children.Add(execute);
            dialog.Opened += (_, _) => dialog.DispatcherQueue.TryEnqueue(() =>
            {
                var safe = FindBackButton(dialog);
                if (safe is null || (!ReferenceEquals(FocusManager.GetFocusedElement(root), safe) &&
                    !safe.Focus(FocusState.Programmatic))) return;
                scroll.IsTabStop = true;
                execute.IsEnabled = execute.IsTabStop = true;
            });
            execute.Click += (_, _) =>
            {
                if (!execute.IsEnabled || scope.IsCancellationRequested || accepted) return;
                accepted = true;
                execute.IsEnabled = false;
                dialog.Hide();
            };
        }

        await gate.ShowAsync(dialog);
        return accepted && !scope.IsCancellationRequested;
    }

    private static Button? FindBackButton(DependencyObject node)
    {
        if (node is Button b && (b.Name == "CloseButton" || Equals(b.Content, Back))) return b;
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(node); i++)
            if (FindBackButton(VisualTreeHelper.GetChild(node, i)) is Button found) return found;
        return null;
    }
}
