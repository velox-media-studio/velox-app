import Foundation

/// How the tabs of an iPad window are laid out.
enum NavigationLayout {
    /// The narrowest window that has room for a sidebar beside the page.
    static let sidebarMinimumWidth: Double = 900

    /// A window lying down and wide enough starts with the sidebar. An upright
    /// or narrow one starts with the tab bar, so that no sidebar covers the page.
    static func startsWithSidebar(width: Double, height: Double) -> Bool {
        width > height && width >= sidebarMinimumWidth
    }
}
