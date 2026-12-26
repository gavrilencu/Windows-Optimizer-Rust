//! The static list of tweaks. Every entry is data: the engine in `mod.rs` knows how to
//! preview, apply, detect and undo each kind of operation.

use super::Op::{self, Feature, HibernateOff, NagleOff, NicPowerOff, NicValue, OneDrive, Power, Task, WindowedOpt};
use super::Page::{Debloat, Dev, Network, System};
use super::Risk::{Extreme, Moderate, Safe};
use super::{Plan, Start, Tweak, t};
use crate::reg::Root;

const fn lm(path: &'static str, name: &'static str, v: u32) -> Op {
    Op::Dword(Root::Machine, path, name, v)
}
const fn cu(path: &'static str, name: &'static str, v: u32) -> Op {
    Op::Dword(Root::User, path, name, v)
}
const fn cu_s(path: &'static str, name: &'static str, v: &'static str) -> Op {
    Op::Text(Root::User, path, name, v)
}
const fn off(name: &'static str) -> Op {
    Op::Service(name, Start::Disabled)
}

const CDM: &str = r"Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager";
const EDGE: &str = r"SOFTWARE\Policies\Microsoft\Edge";
const GAME_STORE: &str = r"System\GameConfigStore";
const MM: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Multimedia\SystemProfile";
const AI: &str = r"SOFTWARE\Policies\Microsoft\Windows\WindowsAI";
const DG: &str = r"SYSTEM\CurrentControlSet\Control\DeviceGuard";

const PRIV: &str = "Privacy & telemetry";
const AIEDGE: &str = "Copilot, Recall, Edge & widgets";
const SVC: &str = "Background services";
const GAME: &str = "Gaming & GPU";
const PWR: &str = "Power & scheduling";
const DESK: &str = "Desktop & background activity";
const SEC: &str = "Security trade-offs";
const TCP: &str = "TCP & traffic";
const NIC: &str = "Network adapter";
const FEAT: &str = "Windows features";
const CODE: &str = "Settings for developers";

pub static TWEAKS: &[Tweak] = &[
    // ---------------------------------------------------------------- Debloat
    t("telemetry", Debloat, PRIV, "Minimum diagnostic data",
      "Sets the diagnostic-data policy to its lowest level and disables the DiagTrack upload service. Home and Pro still send Microsoft's 'Required' data; only Enterprise and Education honour level 0.",
      Safe, &[lm(r"SOFTWARE\Policies\Microsoft\Windows\DataCollection", "AllowTelemetry", 0),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\DataCollection", "DoNotShowFeedbackNotifications", 1),
              off("DiagTrack")]),
    t("telemetry-tasks", Debloat, PRIV, "Telemetry scheduled tasks",
      "Disables the Compatibility Appraiser, CEIP and disk-diagnostic collection tasks. A feature update may switch them back on.",
      Safe, &[Task(r"\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser"),
              Task(r"\Microsoft\Windows\Application Experience\ProgramDataUpdater"),
              Task(r"\Microsoft\Windows\Autochk\Proxy"),
              Task(r"\Microsoft\Windows\Customer Experience Improvement Program\Consolidator"),
              Task(r"\Microsoft\Windows\Customer Experience Improvement Program\UsbCeip"),
              Task(r"\Microsoft\Windows\DiskDiagnostic\Microsoft-Windows-DiskDiagnosticDataCollector")]),
    t("ads-id", Debloat, PRIV, "Advertising ID & tailored experiences",
      "Stops apps using your advertising ID and Windows using diagnostic data for tips and ads.",
      Safe, &[cu(r"Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo", "Enabled", 0),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo", "DisabledByGroupPolicy", 1),
              cu(r"Software\Microsoft\Windows\CurrentVersion\Privacy", "TailoredExperiencesWithDiagnosticDataEnabled", 0),
              cu(r"Software\Microsoft\Siuf\Rules", "NumberOfSIUFInPeriod", 0)]),
    t("suggestions", Debloat, PRIV, "Suggested apps & Start ads",
      "Turns off silently installed promoted apps, Start suggestions, tips and Settings recommendations.",
      Safe, &[cu(CDM, "SilentInstalledAppsEnabled", 0), cu(CDM, "PreInstalledAppsEnabled", 0),
              cu(CDM, "OemPreInstalledAppsEnabled", 0), cu(CDM, "SystemPaneSuggestionsEnabled", 0),
              cu(CDM, "SoftLandingEnabled", 0), cu(CDM, "SubscribedContent-310093Enabled", 0),
              cu(CDM, "SubscribedContent-338388Enabled", 0), cu(CDM, "SubscribedContent-338389Enabled", 0),
              cu(CDM, "SubscribedContent-338393Enabled", 0), cu(CDM, "SubscribedContent-353694Enabled", 0),
              cu(CDM, "SubscribedContent-353696Enabled", 0),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\CloudContent", "DisableWindowsConsumerFeatures", 1)]),
    t("activity", Debloat, PRIV, "Activity history",
      "Stops Windows recording and uploading the apps and files you open.",
      Safe, &[lm(r"SOFTWARE\Policies\Microsoft\Windows\System", "EnableActivityFeed", 0),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\System", "PublishUserActivities", 0),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\System", "UploadUserActivities", 0)]),
    t("web-search", Debloat, PRIV, "Web results in Start search",
      "Keeps Start search local: no Bing results or search suggestions. Applies after sign-out.",
      Safe, &[cu(r"Software\Policies\Microsoft\Windows\Explorer", "DisableSearchBoxSuggestions", 1)]),
    t("wer", Debloat, PRIV, "Windows Error Reporting",
      "Stops crash reports being collected and sent.",
      Moderate, &[lm(r"SOFTWARE\Microsoft\Windows\Windows Error Reporting", "Disabled", 1)])
      .warn("Crash dumps and Reliability Monitor details become less useful when troubleshooting."),

    t("copilot", Debloat, AIEDGE, "Windows Copilot policy",
      "Turns off the Copilot sidebar through policy. Newer builds ship Copilot as an app; remove that in the app list below.",
      Safe, &[cu(r"Software\Policies\Microsoft\Windows\WindowsCopilot", "TurnOffWindowsCopilot", 1),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot", "TurnOffWindowsCopilot", 1)]).builds(19045, u32::MAX),
    t("recall", Debloat, AIEDGE, "Recall & Click to Do",
      "Blocks Recall snapshots and Click to Do through policy. Only has an effect on Copilot+ PCs.",
      Safe, &[lm(AI, "AllowRecallEnablement", 0), lm(AI, "DisableAIDataAnalysis", 1), lm(AI, "DisableClickToDo", 1)])
      .builds(26100, u32::MAX).reboot(),
    t("edge", Debloat, AIEDGE, "Edge background activity & promotions",
      "Stops Edge preloading and running after you close it, and hides its sidebar and recommendations. Edge itself and WebView2 stay installed. Edge will show 'managed by your organization'.",
      Safe, &[lm(EDGE, "StartupBoostEnabled", 0), lm(EDGE, "BackgroundModeEnabled", 0),
              lm(EDGE, "HubsSidebarEnabled", 0), lm(EDGE, "ShowRecommendationsEnabled", 0),
              lm(EDGE, "PersonalizationReportingEnabled", 0), lm(EDGE, "HideFirstRunExperience", 1)]),
    t("widgets", Debloat, AIEDGE, "Widgets",
      "Disables the Windows 11 widgets board and its background processes.",
      Safe, &[lm(r"SOFTWARE\Policies\Microsoft\Dsh", "AllowNewsAndInterests", 0)]).builds(22000, u32::MAX),
    t("feeds", Debloat, AIEDGE, "News and interests",
      "Disables the Windows 10 taskbar news feed.",
      Safe, &[lm(r"SOFTWARE\Policies\Microsoft\Windows\Windows Feeds", "EnableFeeds", 0)]).builds(19041, 21999),

    t("svc-unused", Debloat, SVC, "Rarely used services",
      "Disables Retail Demo, Downloaded Maps Manager and Fax. Services missing on this PC are skipped.",
      Safe, &[off("RetailDemo"), off("MapsBroker"), off("Fax")]),
    t("svc-xbox", Debloat, SVC, "Xbox services",
      "Disables Xbox sign-in, cloud saves and networking.",
      Extreme, &[off("XblAuthManager"), off("XblGameSave"), off("XboxNetApiSvc")])
      .warn("Breaks Game Pass, Xbox sign-in, cloud saves and Microsoft Store multiplayer games."),
    t("svc-dmwap", Debloat, SVC, "Device-management push service",
      "Disables dmwappushservice, which routes telemetry and device-management messages.",
      Extreme, &[off("dmwappushservice")])
      .warn("Breaks Intune/MDM enrolment. Do not use on work or school PCs."),
    t("svc-spooler", Debloat, SVC, "Print Spooler",
      "Disables printing entirely.",
      Extreme, &[off("Spooler")])
      .warn("No printing at all, including Print to PDF."),
    t("onedrive", Debloat, SVC, "Uninstall OneDrive",
      "Runs Microsoft's own OneDrive uninstaller. Your files stay in the cloud and in the local folder. Refuses to run if Desktop, Documents or Pictures are being backed up by OneDrive.",
      Extreme, &[OneDrive])
      .warn("Files marked 'online-only' can then be opened only at onedrive.com until you reinstall."),

    // ----------------------------------------------------------------- System
    t("game-mode", System, GAME, "Game Mode",
      "Keeps Game Mode on, so Windows prioritises the game and holds back driver installs and restart prompts.",
      Safe, &[cu(r"Software\Microsoft\GameBar", "AutoGameModeEnabled", 1),
              cu(r"Software\Microsoft\GameBar", "AllowAutoGameMode", 1)]),
    t("game-dvr", System, GAME, "Background game recording",
      "Turns off Game Bar capture, which can cost frames while it records.",
      Safe, &[cu(GAME_STORE, "GameDVR_Enabled", 0),
              cu(r"Software\Microsoft\Windows\CurrentVersion\GameDVR", "AppCaptureEnabled", 0),
              lm(r"SOFTWARE\Policies\Microsoft\Windows\GameDVR", "AllowGameDVR", 0)]),
    t("hags", System, GAME, "Hardware-accelerated GPU scheduling",
      "Lets the GPU manage its own memory queue. Required for DLSS Frame Generation. Ignored if the GPU or driver lacks support.",
      Safe, &[lm(r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers", "HwSchMode", 2)]).builds(19041, u32::MAX).reboot(),
    t("windowed-opt", System, GAME, "Optimizations for windowed games",
      "Upgrades older DirectX 10/11 windowed games to the low-latency flip model.",
      Safe, &[WindowedOpt]).builds(22000, u32::MAX),
    t("mpo", System, GAME, "Disable Multiplane Overlay (MPO)",
      "A fix for flicker, stutter or black screens with some drivers. Not a general speed-up, and newer Windows builds may ignore it.",
      Moderate, &[lm(r"SOFTWARE\Microsoft\Windows\Dwm", "OverlayTestMode", 5)]).reboot()
      .warn("Can raise latency and power use in windowed games. Use it only if you see flicker."),
    t("fso", System, GAME, "Disable fullscreen optimizations",
      "Asks for classic exclusive fullscreen in older games.",
      Moderate, &[cu(GAME_STORE, "GameDVR_FSEBehaviorMode", 2), cu(GAME_STORE, "GameDVR_HonorUserFSEBehaviorMode", 1),
                  cu(GAME_STORE, "GameDVR_DXGIHonorFSEWindowsCompatible", 1)])
      .warn("Often makes no difference in modern games, and slows down Alt+Tab."),
    t("mmcss", System, GAME, "Multimedia scheduler reserve",
      "Lowers the CPU share reserved for background work during multimedia playback from 20% to 10%. Small effect.",
      Moderate, &[lm(MM, "SystemResponsiveness", 10)]).reboot(),
    t("mouse-accel", System, GAME, "Disable mouse acceleration",
      "Turns off 'Enhance pointer precision'. Applies after sign-out.",
      Moderate, &[cu_s(r"Control Panel\Mouse", "MouseSpeed", "0"), cu_s(r"Control Panel\Mouse", "MouseThreshold1", "0"),
                  cu_s(r"Control Panel\Mouse", "MouseThreshold2", "0")])
      .warn("The pointer will feel different everywhere, not only in games."),

    t("power-high", System, PWR, "High performance power plan",
      "Keeps the CPU at higher clocks.",
      Safe, &[Power(Plan::High)]).warn("Shortens battery life on laptops."),
    t("power-ultimate", System, PWR, "Ultimate Performance power plan",
      "Adds and activates Microsoft's workstation plan, which removes most power-saving delays.",
      Moderate, &[Power(Plan::Ultimate)]).warn("More heat, noise and power use. Not recommended on battery."),
    t("throttling", System, PWR, "Disable power throttling",
      "Stops Windows moving background programs to efficiency mode.",
      Moderate, &[lm(r"SYSTEM\CurrentControlSet\Control\Power\PowerThrottling", "PowerThrottlingOff", 1)]).reboot()
      .warn("Shortens battery life on laptops."),
    t("fast-startup", System, PWR, "Disable Fast Startup",
      "Makes Shut down a full shutdown. Avoids stale-driver problems and dual-boot disk locks, but starts a little slower.",
      Safe, &[lm(r"SYSTEM\CurrentControlSet\Control\Session Manager\Power", "HiberbootEnabled", 0)]),
    t("hibernate", System, PWR, "Disable hibernation",
      "Deletes hiberfil.sys, freeing several GB. Also turns off Fast Startup.",
      Moderate, &[HibernateOff]).warn("A laptop that runs out of battery while asleep loses unsaved work."),

    t("visual-fx", System, DESK, "Reduce visual effects",
      "Turns off transparency, window animations and taskbar animations. Font smoothing stays on. Applies after sign-out.",
      Safe, &[cu(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "EnableTransparency", 0),
              cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "TaskbarAnimations", 0),
              cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\VisualEffects", "VisualFXSetting", 3),
              cu_s(r"Control Panel\Desktop\WindowMetrics", "MinAnimate", "0")]),
    t("startup-delay", System, DESK, "Remove startup app delay",
      "Starts your startup apps immediately after sign-in.",
      Safe, &[cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize", "StartupDelayInMSec", 0)]),
    t("bg-apps", System, DESK, "Block Store apps in the background",
      "Stops Microsoft Store apps running when they are not open. Desktop programs are unaffected.",
      Moderate, &[lm(r"SOFTWARE\Policies\Microsoft\Windows\AppPrivacy", "LetAppsRunInBackground", 2)])
      .warn("Alarms, mail and chat notifications from Store apps may arrive late or not at all."),
    t("sysmain", System, DESK, "Disable SysMain (Superfetch)",
      "Stops preloading of frequently used apps. Can help on PCs with constant disk activity.",
      Moderate, &[off("SysMain")]).warn("Apps may start more slowly. On an SSD there is usually nothing to gain."),
    t("search-index", System, DESK, "Disable search indexing",
      "Stops the Windows Search indexer.",
      Extreme, &[off("WSearch")]).warn("Start and Explorer search become slow and incomplete, and Outlook search stops working properly."),

    t("vbs", System, SEC, "Disable Memory Integrity (HVCI) & VBS",
      "Removes virtualization-based security, which can cost a few percent of FPS on some CPUs. Has no effect if firmware locks it on.",
      Extreme, &[lm(r"SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity", "Enabled", 0),
                 lm(DG, "EnableVirtualizationBasedSecurity", 0)]).reboot().security()
      .warn("SECURITY TRADE-OFF: malicious or vulnerable drivers can then attack the Windows kernel. Some anti-cheat systems refuse to run without it. Never part of a preset."),

    // ---------------------------------------------------------------- Network
    t("delivery-opt", Network, TCP, "Delivery Optimization peer sharing",
      "Windows Update downloads only from Microsoft; your PC stops uploading updates to others.",
      Safe, &[lm(r"SOFTWARE\Policies\Microsoft\Windows\DeliveryOptimization", "DODownloadMode", 0)]),
    t("nagle", Network, TCP, "Disable Nagle & delayed ACK",
      "Sets TCPNoDelay and TcpAckFrequency on connected adapters. Can help older TCP-based games such as MMOs. Most shooters use UDP and will not change.",
      Moderate, &[NagleOff]).reboot().warn("Slightly more network overhead."),
    t("net-throttle", Network, TCP, "Disable multimedia network throttling",
      "Lifts the packet limit Windows applies while audio or video plays. Matters mainly on gigabit links.",
      Moderate, &[lm(MM, "NetworkThrottlingIndex", 0xffff_ffff)]).reboot()
      .warn("Can cause audio crackle on some PCs (higher DPC latency)."),
    t("nic-power", Network, NIC, "Adapter power saving",
      "Stops Windows switching off physical network adapters to save power.",
      Safe, &[NicPowerOff]).reboot(),
    t("nic-eee", Network, NIC, "Energy-Efficient / Green Ethernet",
      "Disables low-power link states that can add wake-up delay or cause drops. Only where the driver offers the setting.",
      Moderate, &[NicValue("*EEE", "0"), NicValue("EnableGreenEthernet", "0")]).reboot(),
    t("nic-rss", Network, NIC, "Receive Side Scaling on",
      "Makes sure network load is spread over several CPU cores. Usually on already.",
      Safe, &[NicValue("*RSS", "1")]).reboot(),
    t("nic-intmod", Network, NIC, "Disable interrupt moderation",
      "The adapter signals every packet at once instead of in batches: a fraction of a millisecond less delay.",
      Moderate, &[NicValue("*InterruptModeration", "0")]).reboot()
      .warn("Raises CPU load noticeably at high throughput and can lower FPS on weaker CPUs."),
    t("svc-remote", Network, "Remote access", "Remote Registry & Remote Assistance",
      "Disables remote registry access and unsolicited remote help. Remote Desktop is not touched.",
      Safe, &[off("RemoteRegistry"),
              lm(r"SYSTEM\CurrentControlSet\Control\Remote Assistance", "fAllowToGetHelp", 0)]),

    // ------------------------------------------------------------ Dev setup
    t("wsl", Dev, FEAT, "WSL 2: Linux inside Windows",
      "Runs Ubuntu, Debian and other Linux systems next to Windows. Docker Desktop uses it too. After the restart, install a distribution from Dev & App Installer.",
      Safe, &[Feature("Microsoft-Windows-Subsystem-Linux"), Feature("VirtualMachinePlatform")]).builds(19041, u32::MAX).reboot(),
    t("hyper-v", Dev, FEAT, "Hyper-V virtual machines",
      "Microsoft's own virtual machine manager. Not in the Home edition.",
      Moderate, &[Feature("Microsoft-Hyper-V-All")]).reboot()
      .warn("VirtualBox and VMware run slower while it is on, and a few games with anti-cheat refuse to start."),
    t("sandbox", Dev, FEAT, "Windows Sandbox",
      "A clean, disposable Windows for trying unknown programs. Everything in it is deleted when you close it. Not in the Home edition.",
      Safe, &[Feature("Containers-DisposableClientVM")]).reboot(),
    t("hypervisor-platform", Dev, FEAT, "Windows Hypervisor Platform",
      "Lets the Android emulator, QEMU and VirtualBox use hardware acceleration together with WSL and Hyper-V.",
      Safe, &[Feature("HypervisorPlatform")]).reboot(),
    t("dev-mode", Dev, CODE, "Developer Mode",
      "Lets you create symbolic links without administrator rights and run apps you are building without a store licence.",
      Moderate, &[lm(r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock", "AllowDevelopmentWithoutDevLicense", 1)])
      .warn("Apps from outside the Store can then be installed without the usual signature checks."),
    t("long-paths", Dev, CODE, "Paths longer than 260 characters",
      "Avoids 'path too long' errors in deep folders such as node_modules. Works in programs that support it; Git has its own switch.",
      Safe, &[lm(r"SYSTEM\CurrentControlSet\Control\FileSystem", "LongPathsEnabled", 1)]).reboot(),
    t("file-ext", Dev, CODE, "Show file extensions",
      "File Explorer shows .txt, .js or .exe after each name. Open a new Explorer window or press F5 to see it.",
      Safe, &[cu(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced", "HideFileExt", 0)]),
];

pub struct Preset {
    pub name: &'static str,
    pub blurb: &'static str,
    pub tweaks: &'static [&'static str],
    /// Also select every app marked Safe, and remove them for all users.
    pub apps: bool,
}

pub static PRESETS: &[Preset] = &[
    Preset {
        name: "Safe Gaming",
        blurb: "Low-risk gaming defaults and fewer ads. Removes no apps, disables no services.",
        tweaks: &["game-mode", "game-dvr", "hags", "windowed-opt", "power-high", "ads-id",
                  "suggestions", "delivery-opt", "startup-delay"],
        apps: false,
    },
    Preset {
        name: "Aggressive FPS / Ping",
        blurb: "Safe Gaming plus Ultimate power plan, fewer effects and low-latency networking. Uses more power.",
        tweaks: &["game-mode", "game-dvr", "hags", "windowed-opt", "power-ultimate", "ads-id",
                  "suggestions", "delivery-opt", "startup-delay", "mmcss", "throttling",
                  "fast-startup", "visual-fx", "bg-apps", "edge", "widgets", "feeds",
                  "nagle", "net-throttle", "nic-power", "nic-eee", "nic-rss"],
        apps: false,
    },
    Preset {
        name: "Extreme Debloat",
        blurb: "All telemetry, AI and ad hooks off, unused services off, and every app marked Safe removed for all users.",
        tweaks: &["telemetry", "telemetry-tasks", "ads-id", "suggestions", "activity", "web-search",
                  "wer", "copilot", "recall", "edge", "widgets", "feeds", "svc-unused",
                  "delivery-opt", "bg-apps", "game-dvr", "startup-delay"],
        apps: true,
    },
];

