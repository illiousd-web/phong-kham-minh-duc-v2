using Microsoft.UI.Xaml.Controls;

namespace MinhDuc.Shell.Pages;

public sealed partial class ClinicalPlaceholder : UserControl
{
    public ClinicalPlaceholder(string title)
    {
        InitializeComponent();
        SectionTitle.Text = title;
    }
}
