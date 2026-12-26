//! Removable Store apps. Names are matched exactly, never by wildcard.

use super::Risk::{self, Extreme, Safe};

pub struct AppxApp {
    pub name: &'static str,
    pub title: &'static str,
    pub risk: Risk,
    pub note: &'static str,
    /// Store product ID for reinstalling; empty when there is no verified ID.
    pub store_id: &'static str,
}

const fn a(name: &'static str, title: &'static str, risk: Risk, store_id: &'static str, note: &'static str) -> AppxApp {
    AppxApp { name, title, risk, note, store_id }
}

pub static APPS: &[AppxApp] = &[
    a("Clipchamp.Clipchamp", "Clipchamp", Safe, "9P1J8S7CCWWT", "Video editor"),
    a("Microsoft.Copilot", "Copilot", Safe, "9NHT9RB2F4HD", "AI assistant app"),
    a("Microsoft.MicrosoftOfficeHub", "Microsoft 365 Copilot (Office hub)", Safe, "9WZDNCRD29V9", "Launcher and ads; installed Office programs are unaffected"),
    a("Microsoft.549981C3F5F10", "Cortana", Safe, "", "Discontinued by Microsoft"),
    a("Microsoft.BingNews", "News", Safe, "9WZDNCRFHVFW", ""),
    a("Microsoft.BingWeather", "Weather", Safe, "9WZDNCRFJ3Q2", ""),
    a("Microsoft.BingSearch", "Bing Search", Safe, "", "Web results in Start search"),
    a("Microsoft.GetHelp", "Get Help", Safe, "9PKDZBMV1H3T", "Some Settings troubleshooters open in this app"),
    a("Microsoft.Getstarted", "Tips", Safe, "", ""),
    a("Microsoft.WindowsFeedbackHub", "Feedback Hub", Safe, "9NBLGGH4R32N", ""),
    a("Microsoft.WindowsMaps", "Maps", Safe, "", "Discontinued; cannot be reinstalled from the Store"),
    a("microsoft.windowscommunicationsapps", "Mail and Calendar (classic)", Safe, "", "Discontinued; replaced by Outlook"),
    a("Microsoft.OutlookForWindows", "Outlook (new)", Safe, "9NRX63209R7B", "Free mail app, not Office Outlook"),
    a("Microsoft.MicrosoftSolitaireCollection", "Solitaire Collection", Safe, "", ""),
    a("Microsoft.MixedReality.Portal", "Mixed Reality Portal", Safe, "", "Discontinued"),
    a("Microsoft.Microsoft3DViewer", "3D Viewer", Safe, "", ""),
    a("Microsoft.People", "People", Safe, "", ""),
    a("Microsoft.SkypeApp", "Skype", Safe, "", "Discontinued"),
    a("Microsoft.PowerAutomateDesktop", "Power Automate", Safe, "9NFTCH6J7FHV", ""),
    a("Microsoft.Todos", "Microsoft To Do", Safe, "9NBLGGH5R558", ""),
    a("Microsoft.YourPhone", "Phone Link", Safe, "9NMPJ99VJBWV", ""),
    a("Microsoft.ZuneVideo", "Movies & TV", Safe, "", ""),
    a("MicrosoftCorporationII.MicrosoftFamily", "Family Safety", Safe, "", "Keep if you use parental controls"),
    a("MicrosoftTeams", "Teams (personal, old)", Safe, "", ""),
    a("MSTeams", "Microsoft Teams", Extreme, "", "Also used for work and school accounts"),
    a("MicrosoftCorporationII.QuickAssist", "Quick Assist", Extreme, "9P7BP5VNWKX5", "Remote help tool"),
    a("Microsoft.WindowsAlarms", "Clock", Extreme, "9WZDNCRFJ3PR", "Alarms and timers"),
    a("Microsoft.WindowsCamera", "Camera", Extreme, "9WZDNCRFJBBG", ""),
    a("Microsoft.WindowsSoundRecorder", "Sound Recorder", Extreme, "9WZDNCRFHWKN", ""),
    a("Microsoft.MicrosoftStickyNotes", "Sticky Notes", Extreme, "9NBLGGH4QGHW", "Notes that are not synced are lost"),
    a("Microsoft.ZuneMusic", "Media Player", Extreme, "9WZDNCRFJ3PT", ""),
    a("Microsoft.Windows.Photos", "Photos", Extreme, "9WZDNCRFJBH4", "Default image viewer"),
    a("Microsoft.Paint", "Paint", Extreme, "9PCFS5B6T72H", ""),
    a("Microsoft.WindowsNotepad", "Notepad", Extreme, "9MSMLRH6LZF3", "Default text editor"),
    a("Microsoft.WindowsCalculator", "Calculator", Extreme, "9WZDNCRFHVN5", ""),
    a("Microsoft.GamingApp", "Xbox", Extreme, "9MV0B5HZVK9Z", "Needed for Game Pass"),
    a("Microsoft.XboxGamingOverlay", "Xbox Game Bar", Extreme, "9NZKPSTSNW4P", "Win+G stops working and games may show 'ms-gamingoverlay' prompts"),
    a("Microsoft.XboxSpeechToTextOverlay", "Xbox speech overlay", Extreme, "", ""),
    a("Microsoft.Xbox.TCUI", "Xbox Live interface", Extreme, "", "Friend invites in Xbox-enabled games stop working"),
    a("Microsoft.XboxIdentityProvider", "Xbox sign-in", Extreme, "", "Breaks sign-in for Minecraft, Forza, Game Pass and others"),
    a("MicrosoftWindows.Client.WebExperience", "Widgets platform", Extreme, "9MSSGKG348SP", "The Widgets policy above is the gentler option"),
    a("Microsoft.StorePurchaseApp", "Store purchase component", Extreme, "", "BREAKS STORE: purchases and licences stop working"),
    a("Microsoft.WindowsStore", "Microsoft Store", Extreme, "", "BREAKS STORE & APP UPDATES: Store apps can no longer be installed or updated, and removed apps are hard to bring back"),
];

/// Components that must never be offered for removal. Checked by a unit test.
#[cfg(test)]
pub const PROTECTED: &[&str] = &[
    "Microsoft.DesktopAppInstaller",
    "Microsoft.SecHealthUI",
    "Microsoft.VCLibs.140.00",
    "Microsoft.UI.Xaml.2.8",
    "Microsoft.AAD.BrokerPlugin",
    "Microsoft.AccountsControl",
    "Microsoft.Windows.ShellExperienceHost",
    "Microsoft.Windows.StartMenuExperienceHost",
    "windows.immersivecontrolpanel",
    "MicrosoftWindows.Client.CBS",
    "MicrosoftWindows.Client.Core",
];
