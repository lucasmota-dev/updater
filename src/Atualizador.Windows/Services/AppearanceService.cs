using System.Collections.ObjectModel;
using System.Windows;
using Atualizador.Windows.Models;
using Microsoft.Win32;

namespace Atualizador.Windows.Services;

/// <summary>
/// Aplica o tema em tempo de execução: troca o dicionário <c>Theme.Light.xaml</c>/<c>Theme.Dark.xaml</c>
/// dentro dos recursos do app. Como todas as telas usam <c>DynamicResource</c>, a troca aparece imediatamente.
/// A cor de destaque é fixa (azul padrão, definido em <c>Accent.xaml</c>).
/// </summary>
public sealed class AppearanceService
{
    private const string LightThemeSource = "Resources/Theme.Light.xaml";
    private const string DarkThemeSource = "Resources/Theme.Dark.xaml";
    private readonly AppearancePreferencesStore _preferencesStore;

    public AppearanceService(AppearancePreferencesStore? preferencesStore = null)
    {
        _preferencesStore = preferencesStore ?? new AppearancePreferencesStore();
        Preferences = Normalize(_preferencesStore.Load());
        ApplyTheme(Preferences.Mode);
    }

    public AppearancePreferences Preferences { get; private set; }

    /// <summary>Tema escuro em uso (já resolvido quando o modo é "Sistema"). Usado pela barra de título.</summary>
    public static bool IsDarkThemeApplied { get; private set; }

    public void SetMode(AppearanceMode mode)
    {
        Preferences = Preferences with { Mode = mode };
        ApplyTheme(mode);
        SavePreferences();
    }

    public void RestoreDefaults()
    {
        Preferences = AppearancePreferences.Defaults;
        ApplyTheme(Preferences.Mode);
        SavePreferences();
    }

    /// <summary>Substitui o dicionário de tema atual (ou o insere na primeira posição) e ajusta a barra de título.</summary>
    private static void ApplyTheme(AppearanceMode mode)
    {
        IsDarkThemeApplied = mode switch
        {
            AppearanceMode.Escuro => true,
            AppearanceMode.Claro => false,
            _ => IsSystemDarkTheme()
        };
        WindowTitleBar.ApplyToAll(IsDarkThemeApplied);

        var dictionaries = System.Windows.Application.Current.Resources.MergedDictionaries;
        var dictionary = new ResourceDictionary
        {
            Source = new Uri(IsDarkThemeApplied ? DarkThemeSource : LightThemeSource, UriKind.Relative)
        };
        var index = FindThemeDictionaryIndex(dictionaries);
        if (index >= 0)
        {
            dictionaries[index] = dictionary;
        }
        else
        {
            dictionaries.Insert(0, dictionary);
        }
    }

    /// <summary>Lê a opção "Modo de aplicativo" do Windows (0 = escuro).</summary>
    private static bool IsSystemDarkTheme()
    {
        try
        {
            const string personalizeKey = @"HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
            return Registry.GetValue(personalizeKey, "AppsUseLightTheme", 1) is 0;
        }
        catch (System.Security.SecurityException)
        {
            return false;
        }
    }

    private static int FindThemeDictionaryIndex(Collection<ResourceDictionary> dictionaries)
    {
        for (var index = 0; index < dictionaries.Count; index++)
        {
            if (dictionaries[index].Source?.OriginalString is LightThemeSource or DarkThemeSource)
            {
                return index;
            }
        }

        return -1;
    }

    private void SavePreferences() => _preferencesStore.Save(Preferences);

    /// <summary>Corrige valores inválidos vindos de um arquivo editado à mão.</summary>
    private static AppearancePreferences Normalize(AppearancePreferences preferences)
    {
        var mode = Enum.IsDefined(preferences.Mode) ? preferences.Mode : AppearanceMode.Sistema;
        return new AppearancePreferences(AppearancePreferences.CurrentVersion, mode);
    }
}
