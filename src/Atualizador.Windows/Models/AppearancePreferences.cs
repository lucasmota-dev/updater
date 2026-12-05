namespace Atualizador.Windows.Models;

/// <summary>
/// Conteúdo de <c>preferences.json</c>. <see cref="Version"/> permite descartar arquivos de formatos antigos com segurança.
/// Campos desconhecidos (como a antiga cor de destaque) são ignorados na leitura.
/// </summary>
public sealed record AppearancePreferences(
    int Version,
    AppearanceMode Mode)
{
    public const int CurrentVersion = 1;

    public static AppearancePreferences Defaults { get; } =
        new(CurrentVersion, AppearanceMode.Sistema);
}
