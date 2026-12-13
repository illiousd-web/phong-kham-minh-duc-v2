using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Printing;
using Windows.Graphics.Printing;
using WinRT.Interop;

namespace MinhDuc.Shell;

// Print only the synthetic K5 sample, never the live window or a patient's data.
internal sealed class ShellPrint : IDisposable
{
    private readonly nint hwnd;
    private readonly PrintManager manager;
    private readonly PrintDocument document = new();
    private readonly IPrintDocumentSource source;
    private FrameworkElement? page;
    private string title = "";

    public ShellPrint(Window window)
    {
        hwnd = WindowNative.GetWindowHandle(window);
        manager = PrintManagerInterop.GetForWindow(hwnd);
        source = document.DocumentSource;
        document.Paginate += (_, args) =>
        {
            if (page is not null)
            {
                var size = args.PrintTaskOptions.GetPageDescription(0).PageSize;
                page.Width = size.Width;
                page.Height = size.Height;
                page.Measure(size);
                page.Arrange(new Windows.Foundation.Rect(0, 0, size.Width, size.Height));
            }
            document.SetPreviewPageCount(1, PreviewPageCountType.Final);
        };
        document.GetPreviewPage += (_, _) => { if (page is not null) document.SetPreviewPage(1, page); };
        document.AddPages += (_, _) =>
        {
            if (page is not null) document.AddPage(page);
            document.AddPagesComplete();
        };
        manager.PrintTaskRequested += PrintTaskRequested;
    }

    public async Task<bool> ShowAsync(string heading, string disclaimer)
    {
        title = heading;
        var layout = new StackPanel { Padding = new Thickness(48), Spacing = 12, RequestedTheme = ElementTheme.Light };
        layout.Children.Add(new TextBlock { Text = heading, TextWrapping = TextWrapping.Wrap });
        layout.Children.Add(new TextBlock { Text = disclaimer, TextWrapping = TextWrapping.Wrap });
        page = layout;
        return await PrintManagerInterop.ShowPrintUIForWindowAsync(hwnd);
    }

    private void PrintTaskRequested(PrintManager sender, PrintTaskRequestedEventArgs args) =>
        args.Request.CreatePrintTask(title, request => request.SetSource(source));

    public void Dispose()
    {
        manager.PrintTaskRequested -= PrintTaskRequested;
        page = null;
    }
}
