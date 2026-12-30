import SwiftUI
#if os(iOS)
import UIKit
#endif

#if os(macOS)
@main
struct VeloxApp: App {
    @State private var appModel: AppModel
    @State private var initialTab: RootView.AppTab

    init() {
        let configuration = LaunchConfiguration()
        #if DEBUG
        let behavior: SampleBehavior
        switch configuration.caseName {
        case "loading": behavior = .loading
        case "failure": behavior = .failOnce
        default: behavior = .normal
        }
        let client: any LibraryClient = SampleLibraryClient(
            scenario: SampleScenario(caseName: configuration.caseName, behavior: behavior)
        )
        let continueItem: ContinueWatchingItem? = SampleData.continueWatching
        let initialPath = SampleData.initialPath(for: configuration)
        #else
        let client: any LibraryClient = EmptyLibraryClient()
        let continueItem: ContinueWatchingItem? = nil
        let initialPath: [LibraryRoute] = []
        #endif
        let model = AppModel(
            client: client,
            configuration: configuration,
            continueWatching: continueItem,
            initialLibraryPath: initialPath
        )
        _appModel = State(initialValue: model)
        _initialTab = State(initialValue: configuration.page == .sources ? .sources : (configuration.page == .search ? .search : .library))
        #if DEBUG
        if let path = MacSnapshotRunner.path() {
            MacSnapshotRunner.schedule(path: path, configuration: configuration, model: model, initialPath: initialPath)
        }
        #endif
    }

    var body: some Scene {
        WindowGroup {
            RootView(initialTab: initialTab, initialLibraryPath: appModel.initialLibraryPath)
                .environment(appModel)
                .environment(\.locale, appModel.locale)
                .environment(\.veloxAppearance, appModel.preferredColorScheme)
                .modifier(AppPaletteEnvironment(preferred: appModel.preferredColorScheme))
                .preferredColorScheme(appModel.preferredColorScheme)
                .veloxDynamicType(appModel.dynamicTypeSizeOverride)
        }
        #if os(macOS)
        .defaultSize(width: 1180, height: 760)
        #endif
    }
}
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
        let configuration = LaunchConfiguration()
        #if DEBUG
        let behavior: SampleBehavior
        switch configuration.caseName {
        case "loading": behavior = .loading
        case "failure": behavior = .failOnce
        default: behavior = .normal
        }
        let client: any LibraryClient = SampleLibraryClient(
            scenario: SampleScenario(caseName: configuration.caseName, behavior: behavior)
        )
        let continueItem: ContinueWatchingItem? = SampleData.continueWatching
        let initialPath = SampleData.initialPath(for: configuration)
        #else
        let client: any LibraryClient = EmptyLibraryClient()
        let continueItem: ContinueWatchingItem? = nil
        let initialPath: [LibraryRoute] = []
        #endif
        let model = AppModel(
            client: client,
            configuration: configuration,
            continueWatching: continueItem,
            initialLibraryPath: initialPath
        )
        let initialTab: RootView.AppTab = configuration.page == .sources ? .sources : (configuration.page == .search ? .search : .library)
        let root = RootView(initialTab: initialTab, initialLibraryPath: initialPath)
            .environment(model)
            .environment(\.locale, model.locale)
            .environment(\.veloxAppearance, model.preferredColorScheme)
            .modifier(AppPaletteEnvironment(preferred: model.preferredColorScheme))
            .veloxDynamicType(model.dynamicTypeSizeOverride)
        let appearance = UINavigationBarAppearance()
        appearance.configureWithTransparentBackground()
        appearance.backgroundColor = .clear
        appearance.shadowColor = .clear
        UINavigationBar.appearance().standardAppearance = appearance
        UINavigationBar.appearance().scrollEdgeAppearance = appearance
        UINavigationBar.appearance().compactAppearance = appearance
        let defaultStyle: UIStatusBarStyle = model.preferredColorScheme == .dark ? .lightContent : .darkContent
        StatusBarStyleStore.shared.defaultStyle = defaultStyle
        StatusBarStyleStore.shared.style = defaultStyle
        let hosting = VeloxHostingController(rootView: AnyView(root))
        let window = UIWindow(windowScene: windowScene)
        window.backgroundColor = .white
        window.rootViewController = hosting
        self.window = window
        StatusBarStyleStore.shared.controller = hosting
        window.makeKeyAndVisible()
    }
}

@MainActor
final class VeloxHostingController: UIHostingController<AnyView> {
    override var childForStatusBarStyle: UIViewController? { nil }
    override var preferredStatusBarStyle: UIStatusBarStyle {
        return StatusBarStyleStore.shared.style
    }
}

@MainActor
final class StatusBarStyleStore {
    static let shared = StatusBarStyleStore()
    weak var controller: UIViewController?
    var defaultStyle: UIStatusBarStyle = .darkContent
    var style: UIStatusBarStyle = .darkContent {
        didSet {
            guard oldValue != style else { return }
            controller?.setNeedsStatusBarAppearanceUpdate()
        }
    }

    func resetToDefault() {
        style = defaultStyle
    }
}

extension View {
    func veloxStatusBarStyle(_ style: UIStatusBarStyle, resetOnDisappear: Bool = true) -> some View {
        self
            .onAppear { StatusBarStyleStore.shared.style = style }
            .onChange(of: style) { _, newValue in
                StatusBarStyleStore.shared.style = newValue
            }
            .onDisappear {
                if resetOnDisappear {
                    StatusBarStyleStore.shared.resetToDefault()
                }
            }
    }
}
#endif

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
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) {
            let size = requestedSize()
            let root = RootView(initialTab: .library, initialLibraryPath: initialPath)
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
