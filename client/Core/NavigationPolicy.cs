namespace MinhDuc.Core;

public enum Screen { Reception, Queue, Exam, Prescription }
public enum Shortcut { None, Reception, PrintPreview }

/// <summary>Navigation only. The API makes all actual authorization decisions.</summary>
public static class NavigationPolicy
{
    public static bool Allows(Screen screen, IReadOnlyCollection<string> roles) => screen switch
    {
        Screen.Reception => roles.Contains("reception"),
        Screen.Queue => roles.Contains("reception") || roles.Contains("doctor") || roles.Contains("nurse") || roles.Contains("manager"),
        // Prescription is a placeholder in the physician's clinical workflow, not a pharmacy module.
        Screen.Exam or Screen.Prescription => roles.Contains("doctor"),
        _ => false
    };

    public static Shortcut Resolve(bool signedIn, IReadOnlyCollection<string> roles, Screen? screen, int key)
    {
        if (!signedIn) return Shortcut.None;
        return key switch
        {
            2 when Allows(Screen.Reception, roles) => Shortcut.Reception,
            4 when screen is Screen current && Allows(current, roles) => Shortcut.PrintPreview,
            _ => Shortcut.None
        };
    }
}
