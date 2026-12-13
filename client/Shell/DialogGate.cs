using Microsoft.UI.Xaml.Controls;

namespace MinhDuc.Shell;

// WinUI supports only one ContentDialog at a time for the shared XamlRoot.
public sealed class DialogGate
{
    private ContentDialog? active;
    public bool IsOpen => active is not null;

    public async Task<ContentDialogResult> ShowAsync(ContentDialog dialog)
    {
        if (active is not null || dialog.XamlRoot is null) return ContentDialogResult.None;
        active = dialog;
        try { return await dialog.ShowAsync(); }
        finally { active = null; }
    }

    public void Close() => active?.Hide();
}
