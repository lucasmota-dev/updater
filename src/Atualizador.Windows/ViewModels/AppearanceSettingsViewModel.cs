using Atualizador.Windows.Models;
using Atualizador.Windows.Services;

namespace Atualizador.Windows.ViewModels;

/// <summary>
/// Seção "Aparência" de Configurações: tema (Sistema/Claro/Escuro).
/// A mudança é aplicada na hora e salva pelo <see cref="AppearanceService"/>.
/// </summary>
public sealed class AppearanceSettingsViewModel : ViewModelBase
{
    private readonly AppearanceService _appearanceService;
    private AppearanceMode _selectedMode;

    public AppearanceSettingsViewModel(AppearanceService appearanceService)
    {
        _appearanceService = appearanceService;
        _selectedMode = appearanceService.Preferences.Mode;
        RestoreDefaultsCommand = new DelegateCommand(RestoreDefaults);
    }

    public IReadOnlyList<AppearanceMode> AvailableModes { get; } = Enum.GetValues<AppearanceMode>();

    public AppearanceMode SelectedMode
    {
        get => _selectedMode;
        set
        {
            if (SetProperty(ref _selectedMode, value))
            {
                _appearanceService.SetMode(value);
            }
        }
    }

    public DelegateCommand RestoreDefaultsCommand { get; }

    private void RestoreDefaults()
    {
        _appearanceService.RestoreDefaults();

        // O campo é alterado diretamente para não disparar SetMode de novo.
        _selectedMode = _appearanceService.Preferences.Mode;
        OnPropertyChanged(nameof(SelectedMode));
    }
}
