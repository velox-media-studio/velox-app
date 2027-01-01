import SwiftUI
import VeloxPlayer
#if os(iOS)
import UIKit
#endif

/// The data the app starts on: the library itself when the core is open,
/// otherwise sample screens, which a release build has none of.
private struct LaunchClients {
    let client: any LibraryClient
    let browse: any LibraryBrowseClient
    let initialPath: [LibraryRoute]
    let search: any SearchClient

    init(configuration: LaunchConfiguration) {
        if let host = CoreBootstrap.host {
            client = CoreLibraryClient(host: host)
            browse = CoreLibraryBrowseClient(host: host)
            initialPath = []
            search = CoreSearchClient(host: host)
            return
        }
        #if DEBUG
        let behavior: SampleBehavior
        switch configuration.caseName {
        case "loading": behavior = .loading
        case "failure": behavior = .failOnce
        default: behavior = .normal
        }
        client = SampleLibraryClient(
            scenario: SampleScenario(caseName: configuration.caseName, behavior: behavior)
        )
        browse = SampleLibraryBrowseClient(caseName: configuration.caseName)
        initialPath = SampleData.initialPath(for: configuration)
        search = SampleSearchClient(caseName: configuration.caseName)
        #else
        client = EmptyLibraryClient()
        browse = EmptyLibraryBrowseClient()
        initialPath = []
        search = EmptySearchClient()
        #endif
    }
}

#if os(macOS)
import AppKit

@main
struct VeloxApp: App {
    @NSApplicationDelegateAdaptor(VeloxAppDelegate.self) private var appDelegate
    @State private var appModel: AppModel
    @State private var initialTab: RootView.AppTab

    init() {
        CoreBootstrap.start()
        let configuration = LaunchConfiguration()
        let launch = LaunchClients(configuration: configuration)
        let initialPath = launch.initialPath
        let model = AppModel(
            client: launch.client,
            configuration: configuration,
            initialLibraryPath: initialPath,
            browse: launch.browse,
            search: launch.search
        )
        _appModel = State(initialValue: model)
        _initialTab = State(initialValue: RootView.AppTab(page: configuration.page))
        #if DEBUG
        if let path = MacSnapshotRunner.path() {
            MacSnapshotRunner.schedule(path: path, configuration: configuration, model: model, initialPath: initialPath)
        } else if let mode = MacQuitTestRunner.mode() {
            MacQuitTestRunner.schedule(mode: mode, model: model)
        }
        #endif
    }

    var body: some Scene {
        WindowGroup {
            RootView(initialTab: initialTab, initialLibraryPath: appModel.initialLibraryPath)
                .environment(appModel)
                .environment(\.locale, appModel.locale)
                .modifier(AppAppearance(model: appModel))
                .veloxDynamicType(appModel.dynamicTypeSizeOverride)
        }
        #if os(macOS)
        // Unit tests run inside the app, which must stay out of the way.
        .defaultLaunchBehavior(VeloxAppDelegate.hostsUnitTests ? .suppressed : .automatic)
        .defaultSize(width: 1180, height: 760)
        .commands {
            CommandGroup(replacing: .appSettings) {
                Button {
                    NotificationCenter.default.post(name: .veloxOpenSettings, object: nil)
                } label: {
                    Text(verbatim: SettingsStrings(locale: appModel.locale)("title") + "…")
                }
                .keyboardShortcut(",", modifiers: .command)
            }
            CommandGroup(replacing: .newItem) {
                Button {
                    NotificationCenter.default.post(name: .veloxOpenFile, object: nil)
                } label: {
                    Text("player.openFile")
                }
                .keyboardShortcut("o", modifiers: .command)
            }
        }
        #endif
    }
}
/// Gives the player a bounded chance to save progress and tear down before
/// the process exits. Covers Command-Q, the menu item, and Dock quit because
/// AppKit routes all of them through `applicationShouldTerminate`.
final class VeloxAppDelegate: NSObject, NSApplicationDelegate {
    private var terminationStarted = false

    nonisolated static var hostsUnitTests: Bool {
        ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        // No window, no Dock icon and no taking the focus from what is in use.
        if Self.hostsUnitTests { NSApp.setActivationPolicy(.prohibited) }
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        if terminationStarted { return .terminateLater }
        terminationStarted = true
        let finished = DispatchSemaphore(value: 0)
        // `terminate` may have been called from inside a main-queue block, and the
        // main queue runs nothing else until that block returns. So the teardown
        // starts here, and the reply below goes through the run loop.
        // The player goes first: it saves its progress into the core's database.
        let core = CoreBootstrap.host
        PlayerModel.shared.shutdown {
            core?.shutdownNow()
            finished.signal()
        }
        DispatchQueue.global(qos: .userInitiated).async {
            // Never block the main thread; if teardown stalls, quit anyway.
            #if DEBUG
            let started = Date()
            #endif
            let result = finished.wait(timeout: .now() + 2.0)
            #if DEBUG
            MacQuitTestRunner.record(
                "teardown=\(result == .success ? "done" : "timeout") ms=\(Int(Date().timeIntervalSince(started) * 1000))"
            )
            #endif
            if result == .timedOut {
                // mpv's threads are still running, and `exit` would free the
                // globals they use.
                _exit(0)
            }
            RunLoop.main.perform(inModes: [.common, .modalPanel]) {
                MainActor.assumeIsolated {
                    sender.reply(toApplicationShouldTerminate: true)
                }
            }
            CFRunLoopWakeUp(CFRunLoopGetMain())
        }
        return .terminateLater
    }
}

#if DEBUG
@MainActor
enum MacQuitTestRunner {
    static func mode() -> String? {
        mode(in: ProcessInfo.processInfo.arguments)
    }

    private nonisolated static func mode(in args: [String]) -> String? {
        guard let index = args.firstIndex(of: "-veloxQuitTest"), args.indices.contains(index + 1) else { return nil }
        return args[index + 1]
    }

    static func schedule(mode: String, model: AppModel) {
        let args = ProcessInfo.processInfo.arguments
        guard let index = args.firstIndex(of: "-veloxTestFile"), args.indices.contains(index + 1) else { return }
        let url = URL(fileURLWithPath: args[index + 1])
        Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(300))
            let player = PlayerModel.shared
            model.playerPresented = true
            switch mode {
            case "playing":
                player.open(url: url)
                _ = await wait(timeout: 10) { player.status == .playing }
            case "paused":
                player.open(url: url, paused: true)
                _ = await wait(timeout: 10) { player.status == .paused || (player.status != .loading && player.paused) }
            case "opening":
                // Quit as soon as the session has been asked to open.
                player.open(url: url)
                _ = await wait(timeout: 10, every: .milliseconds(1)) { player.debugOpenDispatched }
            default:
                break
            }
            // Quit from inside this task, or from the run loop the way Command-Q
            // and the menu item arrive.
            let fromTask = args.contains("-veloxQuitFromTask")
            record("mode=\(mode) status=\(player.status) from=\(fromTask ? "task" : "runloop") dispatched=\(player.debugOpenDispatched)")
            if fromTask {
                NSApp.terminate(nil)
            } else {
                RunLoop.main.perform {
                    MainActor.assumeIsolated { NSApp.terminate(nil) }
                }
            }
        }
    }

    /// Appends one line to the `-veloxTestOut` file, when given.
    nonisolated static func record(_ line: String) {
        let args = ProcessInfo.processInfo.arguments
        guard mode(in: args) != nil,
              let index = args.firstIndex(of: "-veloxTestOut"), args.indices.contains(index + 1) else { return }
        let url = URL(fileURLWithPath: args[index + 1])
        if !FileManager.default.fileExists(atPath: url.path) {
            FileManager.default.createFile(atPath: url.path, contents: nil)
        }
        guard let handle = try? FileHandle(forWritingTo: url) else { return }
        defer { try? handle.close() }
        _ = try? handle.seekToEnd()
        try? handle.write(contentsOf: Data((line + "\n").utf8))
    }

    private static func wait(
        timeout: Double, every interval: Duration = .milliseconds(25), condition: @MainActor () -> Bool
    ) async -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if condition() { return true }
            try? await Task.sleep(for: interval)
        }
        return condition()
    }
}
#endif

#else
@main
@MainActor
final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        return true
    }

    func application(
        _ application: UIApplication,
        configurationForConnecting connectingSceneSession: UISceneSession,
        options: UIScene.ConnectionOptions
    ) -> UISceneConfiguration {
        let configuration = UISceneConfiguration(name: "Default", sessionRole: connectingSceneSession.role)
        configuration.delegateClass = SceneDelegate.self
        return configuration
    }
}

@MainActor
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?

    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options connectionOptions: UIScene.ConnectionOptions) {
        guard let windowScene = scene as? UIWindowScene else { return }
        CoreBootstrap.start()
        let configuration = LaunchConfiguration()
        let launch = LaunchClients(configuration: configuration)
        let initialPath = launch.initialPath
        #if DEBUG
        if CoreBootstrap.host == nil { PictureStress.start(caseName: configuration.caseName) }
        #endif
        let model = AppModel(
            client: launch.client,
            configuration: configuration,
            initialLibraryPath: initialPath,
            browse: launch.browse,
            search: launch.search
        )
        let root = RootView(initialTab: RootView.AppTab(page: configuration.page), initialLibraryPath: initialPath)
            .environment(model)
            .environment(\.locale, model.locale)
            .modifier(AppAppearance(model: model))
            .veloxDynamicType(model.dynamicTypeSizeOverride)
        let appearance = UINavigationBarAppearance()
        appearance.configureWithTransparentBackground()
        appearance.backgroundColor = .clear
        appearance.shadowColor = .clear
        UINavigationBar.appearance().standardAppearance = appearance
        UINavigationBar.appearance().scrollEdgeAppearance = appearance
        UINavigationBar.appearance().compactAppearance = appearance
        let defaultStyle = AppAppearance.statusBarStyle(model.preferredColorScheme)
        StatusBarStyleStore.shared.defaultStyle = defaultStyle
        let hosting = VeloxHostingController(rootView: AnyView(root))
        let window = UIWindow(windowScene: windowScene)
        window.backgroundColor = UIColor(named: "LaunchBackground")
        window.rootViewController = hosting
        self.window = window
        StatusBarStyleStore.shared.controller = hosting
        window.makeKeyAndVisible()
        #if DEBUG
        if ProcessInfo.processInfo.arguments.contains("-uiLandscape") {
            windowScene.requestGeometryUpdate(.iOS(interfaceOrientations: .landscapeRight))
        }
        #endif
    }
}

@MainActor
final class VeloxHostingController: UIHostingController<AnyView> {
    override var childForStatusBarStyle: UIViewController? { nil }
    override var preferredStatusBarStyle: UIStatusBarStyle {
        return StatusBarStyleStore.shared.style
    }
    /// The player turns the phone on its side and back.
    override var supportedInterfaceOrientations: UIInterfaceOrientationMask {
        PlayerOrientation.shared.mask ?? super.supportedInterfaceOrientations
    }
}

@MainActor
final class StatusBarStyleStore {
    static let shared = StatusBarStyleStore()
    weak var controller: UIViewController?
    var defaultStyle: UIStatusBarStyle = .darkContent { didSet { update() } }
    /// Set while the player is up, over whatever the pages under it claim.
    var playerStyle: UIStatusBarStyle? { didSet { update() } }
    private var claims = StatusBarClaims<UIStatusBarStyle>()
    private var pages = 0
    private var shown: UIStatusBarStyle?

    var style: UIStatusBarStyle { playerStyle ?? claims.top ?? defaultStyle }

    func newPage() -> Int {
        pages += 1
        return pages
    }

    func appear(_ page: Int, _ style: UIStatusBarStyle) {
        claims.appear(page, style)
        update()
    }

    func change(_ page: Int, _ style: UIStatusBarStyle) {
        claims.change(page, style)
        update()
    }

    func disappear(_ page: Int) {
        claims.disappear(page)
        update()
    }

    private func update() {
        guard shown != style else { return }
        shown = style
        controller?.setNeedsStatusBarAppearanceUpdate()
    }
}

private struct StatusBarClaim: ViewModifier {
    let style: UIStatusBarStyle
    @State private var page = StatusBarStyleStore.shared.newPage()

    func body(content: Content) -> some View {
        content
            .onAppear { StatusBarStyleStore.shared.appear(page, style) }
            .onChange(of: style) { _, newValue in
                StatusBarStyleStore.shared.change(page, newValue)
            }
            .onDisappear { StatusBarStyleStore.shared.disappear(page) }
    }
}

extension View {
    func veloxStatusBarStyle(_ style: UIStatusBarStyle) -> some View {
        modifier(StatusBarClaim(style: style))
    }
}
#endif

/// Applies the chosen appearance, at once when the choice changes.
struct AppAppearance: ViewModifier {
    let model: AppModel

    func body(content: Content) -> some View {
        content
            .environment(\.veloxAppearance, model.preferredColorScheme)
            .modifier(AppPaletteEnvironment(preferred: model.preferredColorScheme))
            // On iOS the pages say which scheme they want themselves.
            #if os(macOS)
            .preferredColorScheme(model.preferredColorScheme)
            #endif
            .onChange(of: model.preferredColorScheme) { _, scheme in
                apply(scheme)
            }
    }

    /// Going back to the system appearance does not always clear what an
    /// earlier choice set on the window, so the window is told directly.
    private func apply(_ scheme: ColorScheme?) {
        #if os(iOS)
        let style = Self.statusBarStyle(scheme)
        StatusBarStyleStore.shared.defaultStyle = style
        guard scheme == nil else { return }
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows { window.overrideUserInterfaceStyle = .unspecified }
        }
        #else
        guard scheme == nil else { return }
        for window in NSApplication.shared.windows { window.appearance = nil }
        #endif
    }

    #if os(iOS)
    static func statusBarStyle(_ scheme: ColorScheme?) -> UIStatusBarStyle {
        switch scheme {
        case .dark: .lightContent
        case .light: .darkContent
        default: .default
        }
    }
    #endif
}

struct AppPaletteEnvironment: ViewModifier {
    let preferred: ColorScheme?
    @Environment(\.colorScheme) private var systemScheme

    func body(content: Content) -> some View {
        content.environment(\.colorScheme, preferred ?? systemScheme)
    }
}

#if os(macOS) && DEBUG
import AppKit

@MainActor
enum MacSnapshotRunner {
    static func path() -> String? {
        let args = ProcessInfo.processInfo.arguments
        guard let index = args.firstIndex(of: "-snapshot"), args.indices.contains(index + 1) else { return nil }
        return args[index + 1]
    }

    static func requestedSize() -> NSSize {
        let args = ProcessInfo.processInfo.arguments
        if let index = args.firstIndex(of: "-snapshotSize"), args.indices.contains(index + 1) {
            let parts = args[index + 1].lowercased().split(separator: "x")
            if parts.count == 2, let w = Double(parts[0]), let h = Double(parts[1]) {
                return NSSize(width: w, height: h)
            }
        }
        return NSSize(width: 1280, height: 800)
    }

    static func schedule(path: String, configuration: LaunchConfiguration, model: AppModel, initialPath: [LibraryRoute]) {
        let app = NSApplication.shared
        app.setActivationPolicy(.prohibited)
        // The launch cover follows the system's appearance, not the app's.
        if let appearance = configuration.appearance {
            app.appearance = NSAppearance(named: appearance == .dark ? .darkAqua : .aqua)
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
            let size = requestedSize()
            let root = RootView(initialTab: RootView.AppTab(page: configuration.page), initialLibraryPath: initialPath)
                .environment(model)
                .environment(\.locale, model.locale)
                .preferredColorScheme(model.preferredColorScheme)
                .veloxDynamicType(model.dynamicTypeSizeOverride)
            let hosting = NSHostingView(rootView: root)
            hosting.frame = NSRect(origin: .zero, size: size)
            let window = NSWindow(
                contentRect: NSRect(origin: .zero, size: size),
                styleMask: [.borderless],
                backing: .buffered,
                defer: false
            )
            window.contentView = hosting
            window.setContentSize(size)
            window.setFrameOrigin(NSPoint(x: -20000, y: -20000))
            window.orderFrontRegardless()
            window.layoutIfNeeded()
            hosting.layoutSubtreeIfNeeded()
            DispatchQueue.main.asyncAfter(deadline: .now() + 1.6) {
                window.layoutIfNeeded()
                hosting.layoutSubtreeIfNeeded()
                hosting.displayIfNeeded()
                let rect = hosting.bounds
                if let rep = NSBitmapImageRep(
                    bitmapDataPlanes: nil,
                    pixelsWide: Int(rect.width),
                    pixelsHigh: Int(rect.height),
                    bitsPerSample: 8,
                    samplesPerPixel: 4,
                    hasAlpha: true,
                    isPlanar: false,
                    colorSpaceName: .deviceRGB,
                    bytesPerRow: 0,
                    bitsPerPixel: 0
                ) {
                    rep.size = rect.size
                    hosting.cacheDisplay(in: rect, to: rep)
                    if let data = rep.representation(using: .png, properties: [:]) {
                        try? data.write(to: URL(fileURLWithPath: path))
                    }
                }
                exit(0)
            }
        }
    }
}
#endif
