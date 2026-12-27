using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Watchip.Controls;
using Watchip.Core;

namespace Watchip.Views;

/// <summary>Searching the server's subtitle sites for the video playing, and downloading one.</summary>
public sealed partial class OnlineSubtitlesDialog : ContentDialog
{
    readonly WatchipApi api;
    readonly Playback playback;
    readonly ComboBox languages = new() { Header = "Language", MinWidth = 220 };
    readonly StackPanel messages = new() { Spacing = 4 };
    readonly StackPanel results = new() { Spacing = 2 };
    readonly TextBlock credit = new()
    {
        Text = "Subtitles provided by OpenSubtitles.com",
        Foreground = Ui.Brush(Ui.Muted),
        FontSize = 12,
        Visibility = Visibility.Collapsed,
    };
    int searches;
    bool downloading;
    bool fillingLanguages;

    public OnlineSubtitlesDialog(WatchipApi api, Playback playback)
    {
        this.api = api;
        this.playback = playback;
        Title = "Find subtitles online";
        CloseButtonText = "Close";
        DefaultButton = ContentDialogButton.Close;
        var panel = new StackPanel { Spacing = 12, MinWidth = 480 };
        panel.Children.Add(languages);
        panel.Children.Add(messages);
        panel.Children.Add(new ScrollViewer { Content = results, MaxHeight = 420 });
        panel.Children.Add(credit);
        Content = panel;
        languages.SelectionChanged += (_, _) =>
        {
            if (!fillingLanguages && languages.SelectedItem is ComboBoxItem { Tag: string code }) _ = Search(code);
        };
        Opened += (_, _) => _ = Search(null);
    }

    /// <summary>The languages to offer first, then every other one by name.</summary>
    void FillLanguages(OnlineSubtitleSearch found)
    {
        fillingLanguages = true;
        languages.Items.Clear();
        var first = found.Languages.Concat([found.Language]).Where(c => c.Length > 0).Distinct().ToList();
        foreach (var code in first) languages.Items.Add(new ComboBoxItem { Content = SubtitleLabels.LanguageName(code), Tag = code });
        var rest = SubtitleLabels.Languages.Where(c => !first.Contains(c)).OrderBy(SubtitleLabels.LanguageName).ToList();
        if (rest.Count > 0 && first.Count > 0) languages.Items.Add(new ComboBoxItem { Content = "──────────", IsEnabled = false });
        foreach (var code in rest) languages.Items.Add(new ComboBoxItem { Content = SubtitleLabels.LanguageName(code), Tag = code });
        languages.SelectedItem = languages.Items.OfType<ComboBoxItem>().FirstOrDefault(i => i.Tag as string == found.Language);
        fillingLanguages = false;
    }

    async Task Search(string? language)
    {
        var search = ++searches;
        results.Children.Clear();
        messages.Children.Clear();
        results.Children.Add(Ui.Loading("Searching…"));
        OnlineSubtitleSearch found;
        try
        {
            found = await api.SearchSubtitles(playback.ItemId, language, playback.Source?.File.Id);
        }
        catch (ApiException e)
        {
            if (search != searches) return;
            results.Children.Clear();
            messages.Children.Add(Message(e.Message));
            return;
        }
        if (search != searches) return;
        if (language == null || languages.Items.Count == 0) FillLanguages(found);
        results.Children.Clear();
        foreach (var error in found.Errors) messages.Children.Add(Message(error));
        credit.Visibility = found.Providers.Any(p => p.Key == "opensubtitles") ? Visibility.Visible : Visibility.Collapsed;
        if (found.Results.Count == 0)
        {
            var name = found.Language.Length > 0 ? SubtitleLabels.LanguageName(found.Language) + " " : "";
            results.Children.Add(Ui.MutedText($"No {name}subtitles found.", 14));
            return;
        }
        foreach (var candidate in found.Candidates) results.Children.Add(Row(candidate));
    }

    static TextBlock Message(string text) => new() { Text = text, Foreground = Ui.Brush(Ui.Muted), TextWrapping = TextWrapping.Wrap };

    Button Row(OnlineSubtitle candidate)
    {
        var texts = new StackPanel();
        texts.Children.Add(new TextBlock { Text = candidate.Release ?? "Untitled", TextWrapping = TextWrapping.Wrap, MaxLines = 2 });
        texts.Children.Add(Ui.MutedText(candidate.Details(), 12));
        var button = new Button
        {
            Content = texts,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            HorizontalContentAlignment = HorizontalAlignment.Left,
            Padding = new Thickness(12, 8, 12, 8),
            BorderThickness = new Thickness(0),
            Background = new Microsoft.UI.Xaml.Media.SolidColorBrush(Microsoft.UI.Colors.Transparent),
        };
        AutomationProperties.SetName(button, candidate.Release ?? "Untitled");
        button.Click += async (_, _) => await Download(candidate);
        return button;
    }

    async Task Download(OnlineSubtitle candidate)
    {
        if (downloading) return;
        downloading = true;
        messages.Children.Clear();
        results.Opacity = 0.5;
        messages.Children.Add(Ui.Loading("Downloading…"));
        try
        {
            var result = await api.DownloadSubtitle(playback.ItemId, candidate, playback.Source?.File.Id, playback.Source?.SessionId);
            playback.AddDownloaded(result);
            Hide();
        }
        catch (ApiException e)
        {
            messages.Children.Clear();
            messages.Children.Add(Message(e.Message));
        }
        finally
        {
            downloading = false;
            results.Opacity = 1;
        }
    }
}
