using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Media;
using MinhDuc.Core;

namespace MinhDuc.Shell.Pages;

internal static class AllergyChip
{
    public static FrameworkElement Create(Allergy value)
    {
        var (text, palette) = ClinicRules.AllergyLabel(value.State);
        var resources = Application.Current.Resources;
        var label = new TextBlock
        {
            Text = text,
            FontSize = (double)resources["ClinicSmallSize"],
            Foreground = (Brush)resources["Allergy" + palette + "Ink"]
        };
        AutomationProperties.SetName(label, "Dị ứng: " + text);
        return new Border
        {
            CornerRadius = (CornerRadius)resources["ControlCornerRadius"],
            BorderThickness = new Thickness(1),
            BorderBrush = (Brush)resources["Allergy" + palette + "Line"],
            Background = (Brush)resources["Allergy" + palette + "Fill"],
            Padding = new Thickness(8, 3, 8, 3),
            Child = label
        };
    }
}
