@preconcurrency import VeloxCoreBindings

nonisolated extension FfiPlayerSession: PlayerLifecycleTarget {}

extension PlayerModel {
    /// Passes on what happened to the app. Nothing has to be told before the
    /// first file is played.
    public func systemChanged(_ event: PlayerLifecycleEvent) {
        if event == .networkChanged { networkChanges += 1 }
        engine?.systemChanged(event)
    }
}

extension PlayerEngine {
    /// In turn with everything else said to the session, off the main thread.
    func systemChanged(_ event: PlayerLifecycleEvent) {
        controlQueue.async { [weak self] in
            guard let session = self?.session else { return }
            event.send(to: session)
        }
    }
}
