using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;
using Windows.System;

namespace MinhDuc.Shell.Pages;

internal static class PrescriptionWarningDialog
{
    internal sealed record Decision(string? Reason);

    public static Task<Decision?> ShowAsync(RxWarning warning, DialogGate dialogs, XamlRoot? root,
        bool allowConfirm, CancellationToken scope) => warning.Kind switch
    {
        RxWarningKind.Match => ShowMatch(warning, dialogs, root, allowConfirm, scope),
        RxWarningKind.Unknown => ShowUnknown(warning, dialogs, root, allowConfirm, scope),
        RxWarningKind.Review => ShowReview(warning, dialogs, root, allowConfirm, scope),
        RxWarningKind.IngredientsMissing => ShowNotice(warning, dialogs, root, scope),
        RxWarningKind.ConfirmationStale or RxWarningKind.VersionStale => ShowNotice(warning, dialogs, root, scope),
        _ => Task.FromResult<Decision?>(null)
    };

    // Different codes describe different decisions. The common chrome never gives
    // WinUI a primary action: the explicit button is part of the content.
    private static Task<Decision?> ShowMatch(RxWarning warning, DialogGate dialogs, XamlRoot? root,
        bool confirm, CancellationToken scope) =>
        Show(warning, dialogs, root, confirm, needsReason: true, scope);

    private static Task<Decision?> ShowUnknown(RxWarning warning, DialogGate dialogs, XamlRoot? root,
        bool confirm, CancellationToken scope) =>
        Show(warning, dialogs, root, confirm, needsReason: true, scope);

    private static Task<Decision?> ShowReview(RxWarning warning, DialogGate dialogs, XamlRoot? root,
        bool confirm, CancellationToken scope) =>
        Show(warning, dialogs, root, confirm, needsReason: false, scope);

    private static Task<Decision?> ShowNotice(RxWarning warning, DialogGate dialogs, XamlRoot? root,
        CancellationToken scope) =>
        Show(warning, dialogs, root, confirm: false, needsReason: false, scope);

    private static async Task<Decision?> Show(RxWarning warning, DialogGate dialogs, XamlRoot? root,
        bool confirm, bool needsReason, CancellationToken scope)
    {
        if (root is null || scope.IsCancellationRequested) return null;
        var content = new StackPanel { Spacing = 12 };
        var detail = new TextBlock { Text = warning.Message, TextWrapping = TextWrapping.Wrap };
        var scrolling = new ScrollViewer
        {
            Content = detail, VerticalScrollBarVisibility = ScrollBarVisibility.Auto, MaxHeight = 285,
            IsTabStop = false
        };
        content.Children.Add(scrolling);

        var dialog = new ContentDialog
        {
            XamlRoot = root, Title = warning.Title, Content = content,
            CloseButtonText = RxWarning.BackText, DefaultButton = ContentDialogButton.Close
        };
        SuppressEnter(dialog);
        SuppressEnter(content);

        // Keep content controls out of the first tab order: native WinUI can
        // choose those before the default button. Re-enable after focusing Close.
        TextBox? reason = null;
        Button? affirmative = null;
        dialog.Opened += (_, _) => dialog.DispatcherQueue.TryEnqueue(() =>
        {
            var safe = FindBackButton(dialog);
            if (safe is null || (!ReferenceEquals(FocusManager.GetFocusedElement(root), safe) &&
                !safe.Focus(FocusState.Programmatic))) return;
            scrolling.IsTabStop = true;
            if (reason is not null) reason.IsEnabled = reason.IsTabStop = true;
            if (affirmative is not null)
            {
                affirmative.IsTabStop = true;
                affirmative.IsEnabled = !needsReason;
            }
        });
        Decision? decision = null;
        if (confirm && warning.CanConfirm && warning.ConfirmText is string text)
        {
            if (needsReason)
            {
                reason = new TextBox
                {
                    Header = "Lý do lưu vượt (bắt buộc)",
                    IsSpellCheckEnabled = false,
                    IsTextPredictionEnabled = false,
                    MaxLength = 500, IsTabStop = false, IsEnabled = false
                };
                content.Children.Add(reason);
            }
            var explicitButton = new Button { Content = text, IsEnabled = false, IsTabStop = false };
            affirmative = explicitButton;
            AutomationProperties.SetHelpText(explicitButton,
                "Chỉ chọn sau khi đã đọc cảnh báo. Có thể dùng phím cách trên nút; Enter không gửi.");
            SuppressEnter(explicitButton);
            if (reason is TextBox input)
                input.TextChanged += (_, _) => explicitButton.IsEnabled = PrescriptionEditor.ValidReason(input.Text);
            explicitButton.Click += (_, _) =>
            {
                if (scope.IsCancellationRequested || !explicitButton.IsEnabled || decision is not null) return;
                var entered = reason?.Text;
                if (needsReason && !PrescriptionEditor.ValidReason(entered ?? "")) return;
                decision = new Decision(entered);
                dialog.Hide();
            };
            content.Children.Add(explicitButton);
        }
        try
        {
            await dialogs.ShowAsync(dialog);
            return !scope.IsCancellationRequested ? decision : null;
        }
        finally
        {
            if (reason is not null)
            {
                reason.Text = "";
                reason.ClearUndoRedoHistory();
            }
        }
    }

    private static Button? FindBackButton(DependencyObject node)
    {
        if (node is Button button && (button.Name == "CloseButton" || button.Content is string label && label == RxWarning.BackText))
            return button;
        for (var i = 0; i < VisualTreeHelper.GetChildrenCount(node); i++)
        {
            var match = FindBackButton(VisualTreeHelper.GetChild(node, i));
            if (match is not null) return match;
        }
        return null;
    }

    internal static void SuppressEnter(UIElement element)
    {
        static void BlockEnter(object sender, KeyRoutedEventArgs args)
        {
            if (args.Key == VirtualKey.Enter) args.Handled = true;
        }
        element.PreviewKeyDown += BlockEnter;
        element.PreviewKeyUp += BlockEnter;
    }
}
