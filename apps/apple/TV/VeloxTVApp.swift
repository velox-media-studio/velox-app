#if os(tvOS)
import SwiftUI

@main
struct VeloxTVApp: App {
    var body: some Scene {
        WindowGroup {
            TVShellRootView()
        }
    }
}

private struct TVShellRootView: View {
    @FocusState private var isFocused: Bool

    var body: some View {
        ZStack {
            // Video surface layer (CAMetalLayer + libmpv vo=gpu-next) attaches beneath controls.
            Color.black.ignoresSafeArea()

            VStack(spacing: 16) {
                Text("Velox")
                    .font(.largeTitle)
                    .bold()
                Text("Apple TV native shell (SwiftUI + CAMetalLayer HDR + AVDisplayCriteria)")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            .focusable()
            .focused($isFocused)
            .onAppear { isFocused = true }
        }
    }
}
#endif
